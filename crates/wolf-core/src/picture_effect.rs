//! Picture effects (command 290, target "Picture"): flash, color, position
//! shift, shake and blinking, layered over a picture's own look, the image
//! filters ([`PictureFilter`]) and the drawing order.
//!
//! Confirmed in Game.exe: the setter (one call per picture in the
//! ID range), the per-frame countdown and the draw-time sums.
//! Colors are kept as Game.exe keeps them, `0..=200` per
//! channel with 100 neutral (`clamp(p / 2 + 100)` from the command's
//! `-200..=200`), and drawn as a signed offset of `(c - 100) * 2.55 * 2` on
//! the `0..=255` channel scale. How the draw applies that offset to the
//! image is not confirmed; the renderer adds it.
//!
//! The command layout is described in [`crate::picture`].

/// Effect type (header bits 4..12 of a 290 command) and its parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureEffect {
    /// Type 0: tints by `color` at once, fading back over `duration`.
    Flash {
        /// Per-channel tint (red, green, blue).
        color: [i32; 3],
        /// Frames the tint fades back over.
        duration: u32,
    },
    /// Type 1: changes the lasting tint to `color` over `duration`.
    AdjustColor {
        /// The lasting per-channel tint.
        color: [i32; 3],
        /// Frames the change takes.
        duration: u32,
    },
    /// Type 2: moves the drawing offset to `(x, y)` over `duration` ("Shift
    /// Position (Final Value)").
    Shift {
        /// Horizontal drawing offset in pixels.
        x: i32,
        /// Vertical drawing offset in pixels.
        y: i32,
        /// Frames the move takes.
        duration: u32,
    },
    /// Type 3: shakes by up to `(x, y)` pixels, `times` half swings of
    /// `2 * half_period` frames (`times >= 100_000` never ends).
    Shake {
        /// Horizontal swing amplitude in pixels.
        x: i32,
        /// Vertical swing amplitude in pixels.
        y: i32,
        /// Number of half swings; `100_000` or more never ends.
        times: i32,
        /// Frames per half swing.
        half_period: u32,
    },
    /// Types 5 ("Blink A (Flicker)") and 6 ("Blink B (Auto Flash)"): tints
    /// by `color` on a cycle of `interval` frames; 0 stops.
    Blink {
        /// Per-channel tint (red, green, blue).
        color: [i32; 3],
        /// Frames per cycle; 0 stops the blink.
        interval: u32,
        /// Whether the blink restarts by itself after each cycle.
        auto_flash: bool,
    },
    /// Type 7 ("Auto Scale"), `[header, duration, first ID, last ID, p1, p2,
    /// p3, _]`: the zoom swells by up to `(x, y)` percent points and
    /// back over `2 * half_period` frames, then rests `rest` frames; 0 stops.
    AutoScale {
        /// Horizontal swell in percent points.
        x: i32,
        /// Vertical swell in percent points.
        y: i32,
        /// Frames the zoom takes to swell (and again to return).
        half_period: u32,
        /// Frames the zoom rests between swells.
        rest: i32,
    },
    /// Type 4 ("Zoom"), `[header, duration, first ID, last ID, p1, p2, p3,
    /// _]`: over `duration` frames the picture is magnified to `percent`
    /// about the screen point `(x, y)`. A zoom set while another runs
    /// continues from the look the first shows now; a `duration` of 0 applies
    /// at once.
    Zoom {
        /// Horizontal screen coordinate of the zoom's center, in pixels.
        x: i32,
        /// Vertical screen coordinate of the zoom's center, in pixels.
        y: i32,
        /// The final magnification in percent.
        percent: i32,
        /// Frames the zoom takes.
        duration: u32,
    },
    /// Types 8 ("Auto Switch Pattern (One)"), 9 (Loop) and 10 (Round Trip),
    /// `[header, interval, first ID, last ID, first, last, _]`: the
    /// pattern goes from `first` to `last` one step every `interval` frames
    /// (already divided by the frame step); 0 stops the switch, and the
    /// picture shows its own pattern.
    AutoPattern {
        /// The first pattern.
        first: i32,
        /// The last pattern.
        last: i32,
        /// Frames per pattern step; 0 stops the switch.
        interval: u32,
        /// What happens at the last pattern.
        mode: PatternMode,
    },
    /// Type 28 ("Change Z-Order"): the picture's drawing order, kept on the
    /// picture ([`crate::picture::Picture::z_order`]) rather than among its
    /// effects. Game.exe stores `p1` at the picture's
    ZOrder(i32),
    /// Type 11 ("Relative Position"): eases an extra pixel offset, added to the
    /// shift and the shake, from its current value to `(x, y)` over `duration`
    /// frames (neutral `(0, 0)`).
    RelPos {
        /// Horizontal offset in pixels (`p1`).
        x: i32,
        /// Vertical offset in pixels (`p2`).
        y: i32,
        /// The divided duration in frames.
        duration: u32,
    },
    /// Type 12 ("Relative Zoom"): eases an extra zoom, in percent, to `(x, y)`
    /// over `duration` frames (neutral `(100, 100)`). It scales the picture
    /// without moving it about a screen point, unlike type 4.
    RelZoom {
        /// Horizontal zoom in percent (`p1`).
        x: i32,
        /// Vertical zoom in percent (`p2`).
        y: i32,
        /// The divided duration in frames.
        duration: u32,
    },
    /// Type 13 ("Relative Angle"): eases an extra angle, in tenths of a
    /// degree, to `angle` over `duration` frames (neutral `0`).
    RelAngle {
        /// The angle added to the picture's own (`p1`).
        angle: i32,
        /// The divided duration in frames.
        duration: u32,
    },
    /// Type 14 ("Relative Opacity"): eases an extra opacity to `opacity` over
    /// `duration` frames (neutral `0`); the sum is clamped to `0..=255` when
    /// drawn, so `-255` hides the picture. `p2` and `p3` are unused.
    RelOpacity {
        /// The opacity added to the picture's own (`p1`).
        opacity: i32,
        /// The divided duration in frames.
        duration: u32,
    },
    /// Type 25 ("Reset Effects"): every effect on the picture goes back to
    /// its neutral state. The picture's look, motion, pattern and Z-order are
    /// kept.
    ResetEffects,
    /// An effect that changes nothing.
    NoOp,
    /// Types 21..=24 and 26: adds an image filter to a file picture's stack,
    /// kept on the picture ([`crate::picture::Picture::filters`]) rather than
    /// among its effects. Text and window pictures take none.
    Filter(PictureFilter),
    /// Type 27 ("Reset Filters"): the picture's filter stack is emptied.
    ResetFilters,
    /// Type 18 (video speed and pause): `p1 <= 0` pauses the picture's video,
    /// `p1 > 0` plays it at `p1` percent of its speed (100 is natural). Only
    /// a video picture reads it; it changes no look.
    VideoSpeed(i32),
    /// Type 19 (video seek): jumps the picture's video to `p1` milliseconds
    /// (negative counts as 0), once.
    VideoSeek(i32),
    /// Type 20 (video volume): the picture's video volume in percent,
    /// clamped to `0..=100`.
    VideoVolume(i32),
    /// Types 15 (copy) and 16 (move): the picture `source` is cloned onto
    /// every ID of the range, replacing what is there. A move also erases
    /// `source` first. Nothing happens when `source` is not shown or is the
    /// only ID of the range. Done by [`crate::picture::Pictures`].
    IdCopy {
        /// ID of the picture to clone.
        source: i32,
        /// Whether the source is erased (type 16) or kept (type 15).
        remove_source: bool,
    },
    /// Types 17, understood but not modelled: the setter
    /// takes the command and the picture's look stays as it is. `value` is
    /// the first parameter (`p1`), `duration` the divided duration.
    Extended {
        /// The effect type number.
        kind: i32,
        /// The first parameter.
        value: i32,
        /// The divided duration in frames.
        duration: u32,
    },
}

/// One image filter of a file picture (command 290 types 21..=24 and 26). The
/// filters of a picture apply to its image in the order they were added and
/// keep each pixel's alpha. The values are the command's, resolved; the
/// renderer does the image arithmetic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureFilter {
    /// Type 21: shifts the hue by `hue` degrees and adjusts saturation and
    /// brightness.
    HsbRelative {
        /// Degrees added to each pixel's hue, as [`Self::relative_hue`] wraps them.
        hue: i32,
        /// Saturation change (`p2`; 255 is the full scale).
        saturation: i32,
        /// Brightness change (`p3`; 255 is the full scale).
        brightness: i32,
    },
    /// Type 22: sets every pixel's hue to `hue` ("colorize") and adjusts
    /// saturation and brightness.
    HsbAbsolute {
        /// The new hue in degrees, as given (`p1`).
        hue: i32,
        /// Saturation change (`p2`; 255 is the full scale).
        saturation: i32,
        /// Brightness change (`p3`; 255 is the full scale).
        brightness: i32,
    },
    /// Type 23: Gaussian blur.
    Gauss {
        /// The blur strength as given (`p1`).
        strength: i32,
    },
    /// Type 24: inverts the red, green and blue channels.
    Invert,
    /// Type 26: maps each color channel linearly from `before_min..=before_max`
    /// to `after_min..=after_max`. All four are `0..=255`.
    Level {
        /// Input level mapped to `after_min` (`p1`).
        before_min: i32,
        /// Input level mapped to `after_max` (`p2`).
        before_max: i32,
        /// Output floor (`p3`).
        after_min: i32,
        /// Output ceiling (the command's duration argument).
        after_max: i32,
    },
}

impl PictureFilter {
    /// Type 21's hue: `((p1 % 360) + 180) % 360 - 180` with C's signed
    /// remainder, which keeps the dividend's sign. A `p1` of `-180..=359` or
    /// its like lands in `-180..180`; one below -180 stays below it
    /// (-200 stays -200, the same turn as 160).
    pub const fn relative_hue(p1: i32) -> i32 {
        p1.wrapping_rem(360)
            .wrapping_add(180)
            .wrapping_rem(360)
            .wrapping_sub(180)
    }

    /// Type 26 from its four parameters, each clamped to a channel level.
    pub fn level(p1: i32, p2: i32, p3: i32, p4: i32) -> Self {
        let [before_min, before_max, after_min, after_max] =
            [p1, p2, p3, p4].map(|level| level.clamp(0, 255));
        Self::Level {
            before_min,
            before_max,
            after_min,
            after_max,
        }
    }
}

/// What an auto pattern switch does at the last pattern (`mode = type - 8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternMode {
    /// Stops there.
    Once,
    /// Starts over at the first pattern.
    Loop,
    /// Goes back to the first, then forward again.
    RoundTrip,
}

/// Neutral channel value.
const NEUTRAL: i32 = 100;
/// Highest channel value.
const MAX_CHANNEL: i32 = 200;
/// [`AutoPatternState::mode`] of a One switch.
const ONCE: i32 = 0;
/// A shake of this many half swings or more never ends.
const ENDLESS_SHAKE: i32 = 100_000;
/// Game.exe's factor from a channel step to the `0..=255` scale, applied,
/// then doubled.
const CHANNEL_SCALE: f64 = 2.55;

/// `steps` away from neutral on the `0..=255` scale.
fn scaled(steps: f64) -> f64 {
    let value = steps * CHANNEL_SCALE;
    value + value
}

/// `value` truncated toward 0. Tints stay within a few thousand.
fn truncate(value: f64) -> i32 {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float-to-int `as` saturates and maps NaN to 0, which is the intended truncation"
    )]
    let value = value.trunc() as i32;
    value
}

impl PictureEffect {
    /// A channel value from a command parameter: `p / 2 + 100` (rounded
    /// toward 0), clamped to `0..=200`.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`parameter / 2` is within +-2^30, so adding 100 cannot overflow"
    )]
    pub fn channel(parameter: i32) -> i32 {
        (parameter / 2 + NEUTRAL).clamp(0, MAX_CHANNEL)
    }
}

/// A value easing linearly from `from` to `to`; `remaining` counts down
/// from `duration`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Ease {
    from: i32,
    to: i32,
    remaining: u32,
    duration: u32,
}

impl Ease {
    fn settled(value: i32) -> Self {
        Self {
            from: value,
            to: value,
            ..Self::default()
        }
    }

    /// `to - (to - from) * remaining / duration`, rounded toward `to`.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the differences are of `i32`s widened to `i64`, `remaining <= duration` keeps `step` within `gap`, and the divisor is at least 1"
    )]
    fn current(&self) -> i32 {
        let gap = i64::from(self.to) - i64::from(self.from);
        let step = gap.wrapping_mul(i64::from(self.remaining)) / i64::from(self.duration.max(1));
        i32::try_from(i64::from(self.to) - step).unwrap_or(self.to)
    }

    /// [`Self::current`] in single precision, away from neutral, as the
    /// draw computes a color channel.
    fn current_f32(&self) -> f64 {
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "the draw computes the channel in single precision, so the integers round to `f32` on purpose"
        )]
        let (to, gap, remaining, duration) = (
            self.to.wrapping_sub(NEUTRAL) as f32,
            self.to.wrapping_sub(self.from) as f32,
            self.remaining as f32,
            self.duration.max(1) as f32,
        );
        f64::from(to - gap * remaining / duration)
    }

    /// Eases from the current value to `to` over `duration`.
    fn restart(&mut self, to: i32, duration: u32) {
        *self = Self {
            from: self.current(),
            to,
            remaining: duration,
            duration,
        };
    }

    fn tick(&mut self) {
        self.remaining = self.remaining.saturating_sub(1);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Shake {
    amplitude: (i32, i32),
    /// Half swings left; its parity sets the swing's side.
    times: i32,
    half_period: u32,
    /// Frames left in this swing, from `2 * half_period`.
    timer: u32,
}

impl Shake {
    fn tick(&mut self) {
        if self.times <= 0 {
            return;
        }
        self.timer = self.timer.saturating_sub(1);
        if self.timer == 0 {
            // An endless shake alternates between two counts.
            if self.times >= ENDLESS_SHAKE && self.times % 2 == 0 {
                self.times = self.times.wrapping_add(2);
            }
            self.times = self.times.wrapping_sub(1);
            self.timer = self.half_period.saturating_mul(2);
        }
    }

    /// The offset: out to the amplitude over the first half of the swing,
    /// back over the second, on the side the count's parity picks.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`i32` and `u32` values widened to `i64` stay below 2^63 (`timer - half` and `half` are below 2^32, the amplitude within 2^31), and `half` is at least 1"
    )]
    fn offset(&self) -> (i32, i32) {
        if self.times <= 0 {
            return (0, 0);
        }
        let side = if self.times % 2 == 1 { 1 } else { -1 };
        let half = i64::from(self.half_period.max(1));
        let timer = i64::from(self.timer);
        let along = |amplitude: i32| {
            let amplitude = i64::from(amplitude);
            let value = if timer >= half {
                amplitude - (timer - half) * amplitude / half
            } else {
                timer * amplitude / half
            };
            i32::try_from(value * side).unwrap_or(0)
        };
        (along(self.amplitude.0), along(self.amplitude.1))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Blink {
    color: [i32; 3],
    interval: u32,
    /// Frames into the cycle.
    phase: u32,
    auto_flash: bool,
}

impl Blink {
    /// Frames in one cycle: there and back for Blink A, one fade for B.
    fn cycle(&self) -> u32 {
        if self.auto_flash {
            self.interval
        } else {
            self.interval.saturating_mul(2)
        }
    }

    fn tick(&mut self) {
        if self.interval > 0 {
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "`interval > 0` was checked above, so the cycle length is at least 1"
            )]
            {
                self.phase = self.phase.wrapping_add(1) % self.cycle();
            }
        }
    }

    /// Frames from the dark point: Blink A `|phase - interval|` (full at
    /// both ends of its cycle), Blink B `interval - phase`.
    fn share_numerator(&self) -> f64 {
        let (interval, phase) = (f64::from(self.interval), f64::from(self.phase));
        if self.auto_flash {
            interval - phase
        } else {
            (phase - interval).abs()
        }
    }
}

/// An auto scale as Game.exe keeps it (setter case 7 of
/// update).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct AutoScale {
    /// Amplitudes in percent points.
    amplitude: (i32, i32),
    /// The half period, 0 for no effect.
    half: i32,
    /// Ticks resting at the end of each cycle.
    rest: i32,
    /// Counts down from `2 * half`; the swell is drawn while it is not
    /// negative.
    counter: i32,
}

impl AutoScale {
    fn new(amplitude: (i32, i32), half_period: u32, rest: i32) -> Self {
        let half = i32::try_from(half_period).unwrap_or(i32::MAX);
        Self {
            amplitude,
            half,
            rest,
            counter: half.wrapping_mul(2),
        }
    }

    /// One frame, whatever the frame step.
    fn tick(&mut self) {
        if self.half > 0 {
            self.counter = self.counter.wrapping_sub(1);
            if self.counter <= self.rest.wrapping_neg() {
                self.counter = self.half.wrapping_mul(2);
            }
        }
    }

    /// Percent points added to the zoom: a triangle wave of the counter
    /// (`half - |counter - half|`) scaled to each amplitude in single
    /// precision, as the draw computes it.
    fn delta(&self) -> (f64, f64) {
        if self.half == 0 || self.counter < 0 {
            return (0.0, 0.0);
        }
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "the operands are `i32`s widened to `i64`"
        )]
        let wave = i64::from(self.half) - (i64::from(self.counter) - i64::from(self.half)).abs();
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "the draw computes the swell in single precision, so the integers round to `f32` on purpose"
        )]
        let along = |amplitude: i32| f64::from(wave as f32 * amplitude as f32 / self.half as f32);
        (along(self.amplitude.0), along(self.amplitude.1))
    }
}

/// The zoom a picture is drawn with: magnified by `percent` about the point
/// `centre` of the game's screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZoomLook {
    /// The point of the game's screen the zoom is centered on, in pixels.
    pub centre: (i32, i32),
    /// The magnification in percent.
    pub percent: i32,
}

/// A zoom as Game.exe keeps it (setter case 4 of
/// update, draw).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Zoom {
    /// Where the zoom ends: centre and percent.
    centre: (i32, i32),
    percent: i32,
    /// Where it started.
    from_centre: (i32, i32),
    from_percent: i32,
    /// Frames the zoom lasts and frames left.
    duration: i32,
    remaining: i32,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            centre: (0, 0),
            percent: NEUTRAL,
            from_centre: (0, 0),
            from_percent: NEUTRAL,
            duration: 0,
            remaining: 0,
        }
    }
}

impl Zoom {
    /// Zooms to `percent` about `centre` over `duration` frames, from the
    /// look this zoom shows now (the setter). A picture at
    /// natural size zooms about the new centre from the first frame.
    fn restart(&mut self, centre: (i32, i32), percent: i32, duration: u32) {
        let span = i64::from(self.duration.max(1));
        let left = i64::from(self.remaining);
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`i32` differences widened to `i64` times `remaining` stay below 2^63, `remaining <= duration` keeps the step within the difference, and `span` is at least 1"
        )]
        let blend = |to: i32, from: i32| {
            let step = (i64::from(to) - i64::from(from)) * left / span;
            i32::try_from(i64::from(to) - step).unwrap_or(to)
        };
        let from_percent = blend(self.percent, self.from_percent);
        let from_centre = if from_percent == NEUTRAL {
            centre
        } else {
            (
                blend(self.centre.0, self.from_centre.0),
                blend(self.centre.1, self.from_centre.1),
            )
        };
        let duration = i32::try_from(duration).unwrap_or(i32::MAX);
        *self = Self {
            centre,
            percent,
            from_centre,
            from_percent,
            duration,
            remaining: duration,
        };
    }

    /// One frame, whatever the frame step: when the last one passes, the
    /// start percent becomes the target.
    fn tick(&mut self) {
        if self.remaining > 0 {
            self.remaining = self.remaining.saturating_sub(1);
            if self.remaining <= 0 {
                self.from_percent = self.percent;
            }
        }
    }

    /// The look the draw computes: `None` when both the target
    /// and the start percent are natural size.
    fn look(&self) -> Option<ZoomLook> {
        if self.percent == NEUTRAL && self.from_percent == NEUTRAL {
            return None;
        }
        if self.remaining < 1 {
            return Some(ZoomLook {
                centre: self.centre,
                percent: self.percent,
            });
        }
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "the draw computes the zoom in single precision, so the integers round to `f32` on purpose"
        )]
        let left = self.remaining as f32 / self.duration as f32;
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "the draw computes the zoom in single precision, so the integers round to `f32` on purpose"
        )]
        let at = |to: i32, from: i32| {
            truncate(f64::from(to as f32 - to.wrapping_sub(from) as f32 * left))
        };
        Some(ZoomLook {
            centre: (
                at(self.centre.0, self.from_centre.0),
                at(self.centre.1, self.from_centre.1),
            ),
            percent: at(self.percent, self.from_percent),
        })
    }
}

/// The return leg of a round trip.
const RETURN_LEG: i32 = -2;

/// An automatic pattern switch as a save holds it, so a load can carry it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoPatternState {
    /// The pattern the switch starts at.
    pub first: i32,
    /// The pattern the switch ends at.
    pub last: i32,
    /// Frames to the next change.
    pub countdown: i32,
    /// Frames between changes, 0 once a one-shot is done.
    pub interval: i32,
    /// 0 once, 1 loop, 2 round trip forward, -2 on its way back.
    pub mode: i32,
    /// The pattern the switch is at.
    pub current: i32,
}

impl AutoPatternState {
    fn new(first: i32, last: i32, interval: u32, mode: PatternMode) -> Self {
        let interval = i32::try_from(interval).unwrap_or(i32::MAX);
        Self {
            first,
            last,
            countdown: interval,
            interval,
            mode: match mode {
                PatternMode::Once => 0,
                PatternMode::Loop => 1,
                PatternMode::RoundTrip => 2,
            },
            current: first,
        }
    }

    /// The pattern a One switch writes into the picture's own pattern, `None` for the
    /// other modes, which never write it.
    const fn written_pattern(&self) -> Option<i32> {
        if self.mode == ONCE {
            Some(self.current)
        } else {
            None
        }
    }

    /// One frame: the countdown drops, and at 0 the pattern takes its next
    /// step. A One switch is done (interval 0) on reaching its last pattern.
    /// Returns the pattern to write into the picture's own, when a One switch stepped.
    fn tick(&mut self) -> Option<i32> {
        if self.interval < 1 {
            return None;
        }
        self.countdown = self.countdown.wrapping_sub(1);
        if self.countdown != 0 {
            return None;
        }
        // `(last - first) / max(|last - first|, 1)`: the sign.
        let step = self.last.wrapping_sub(self.first).signum();
        match self.mode {
            // Only a switch from a pattern to itself gets here.
            ONCE if self.current == self.last => {
                self.interval = 0;
                return None;
            }
            ONCE => {
                self.current = self.current.wrapping_add(step);
                if self.current == self.last {
                    self.interval = 0;
                }
            }
            1 if self.current == self.last => self.current = self.first,
            1 => self.current = self.current.wrapping_add(step),
            2 if self.current == self.last => {
                self.mode = RETURN_LEG;
                self.current = self.current.wrapping_sub(step);
            }
            2 => self.current = self.current.wrapping_add(step),
            RETURN_LEG if self.current == self.first => {
                self.mode = 2;
                self.current = self.current.wrapping_add(step);
            }
            RETURN_LEG => self.current = self.current.wrapping_sub(step),
            _ => {}
        }
        self.countdown = self.interval;
        self.written_pattern()
    }
}

/// A picture's "Shift" as a save holds it: the offset eases from `from` to `to`, with
/// `remaining` of its `duration` frames left, both axes on one clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShiftState {
    /// The horizontal offset the ease started from, in pixels.
    pub x_from: i32,
    /// The horizontal offset it ends on.
    pub x_to: i32,
    /// The vertical offset the ease started from.
    pub y_from: i32,
    /// The vertical offset it ends on.
    pub y_to: i32,
    /// Frames still to go, 0 once settled.
    pub remaining: u32,
    /// Frames the whole ease takes.
    pub duration: u32,
}

/// The effects on one picture. They live and die with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PictureEffects {
    flash_color: [i32; 3],
    flash_remaining: u32,
    flash_duration: u32,
    color: [Ease; 3],
    shift: (Ease, Ease),
    shake: Shake,
    blink: Blink,
    auto_pattern: Option<AutoPatternState>,
    auto_scale: AutoScale,
    zoom: Zoom,
    rel_pos: (Ease, Ease),
    rel_zoom: (Ease, Ease),
    rel_angle: Ease,
    rel_opacity: Ease,
    /// The playback state of a video picture (command 290 types 18..=20);
    /// not saved, a loaded video starts afresh.
    video: VideoControl,
}

/// How a video picture plays, as command 290 types 18..=20 set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoPlayback {
    /// Whether the video advances (a speed of 0 or less pauses it).
    pub playing: bool,
    /// The playback speed in percent (100 is natural); 0 while paused by a
    /// speed command.
    pub speed_pct: i32,
    /// The video's own volume in percent, `0..=100`.
    pub volume_pct: i32,
}

impl Default for VideoPlayback {
    fn default() -> Self {
        Self {
            playing: true,
            speed_pct: 100,
            volume_pct: 100,
        }
    }
}

/// [`VideoPlayback`] plus the seek no one has taken yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct VideoControl {
    playback: VideoPlayback,
    pending_seek_ms: Option<i32>,
}

impl Default for PictureEffects {
    fn default() -> Self {
        Self {
            flash_color: [NEUTRAL; 3],
            flash_remaining: 0,
            flash_duration: 0,
            color: [Ease::settled(NEUTRAL); 3],
            shift: (Ease::default(), Ease::default()),
            shake: Shake::default(),
            blink: Blink::default(),
            auto_pattern: None,
            auto_scale: AutoScale::default(),
            zoom: Zoom::default(),
            rel_pos: (Ease::default(), Ease::default()),
            rel_zoom: (Ease::settled(NEUTRAL), Ease::settled(NEUTRAL)),
            rel_angle: Ease::default(),
            rel_opacity: Ease::default(),
            video: VideoControl::default(),
        }
    }
}

impl PictureEffects {
    /// The automatic pattern switch that is running, if any.
    #[must_use]
    pub fn auto_pattern_state(&self) -> Option<AutoPatternState> {
        self.auto_pattern.filter(|auto| auto.interval > 0)
    }

    /// Puts an automatic pattern switch back as a load finds it. One that is not running
    /// (`None`, or an interval of 0 or less) leaves no switch.
    pub fn set_auto_pattern(&mut self, state: Option<AutoPatternState>) {
        self.auto_pattern = state.filter(|auto| auto.interval > 0);
    }

    /// The picture's shift, settled or still easing.
    #[must_use]
    pub fn shift_state(&self) -> ShiftState {
        let (x, y) = self.shift;
        ShiftState {
            x_from: x.from,
            x_to: x.to,
            y_from: y.from,
            y_to: y.to,
            remaining: x.remaining,
            duration: x.duration,
        }
    }

    /// Puts a shift back as a load finds it.
    pub fn set_shift(&mut self, state: ShiftState) {
        let ease = |from, to| Ease {
            from,
            to,
            remaining: state.remaining.min(state.duration),
            duration: state.duration,
        };
        self.shift = (
            ease(state.x_from, state.x_to),
            ease(state.y_from, state.y_to),
        );
    }

    /// How the picture's video plays now (natural speed and full volume until
    /// command 290 says otherwise).
    pub fn video_playback_state(&self) -> VideoPlayback {
        self.video.playback
    }

    /// The seek, in milliseconds, command 290 type 19 asked for since the last
    /// call; `None` when there is none.
    pub fn take_video_seek_ms(&mut self) -> Option<i32> {
        self.video.pending_seek_ms.take()
    }

    /// Puts the video playback state back to its defaults and drops a seek
    /// not taken yet: a new video picture starts so.
    pub fn reset_video_playback(&mut self) {
        self.video = VideoControl::default();
    }

    /// Starts `effect`, replacing the running effect of its kind. Returns the
    /// pattern to write into the picture's own, when `effect` starts a One
    /// pattern switch.
    pub fn apply(&mut self, effect: PictureEffect) -> Option<i32> {
        match effect {
            PictureEffect::Flash { color, duration } => {
                self.flash_color = color;
                self.flash_remaining = duration;
                self.flash_duration = duration;
            }
            PictureEffect::AdjustColor { color, duration } => self.adjust_color(color, duration),
            PictureEffect::Shift { x, y, duration } => {
                self.shift.0.restart(x, duration);
                self.shift.1.restart(y, duration);
            }
            PictureEffect::Shake {
                x,
                y,
                times,
                half_period,
            } => self.start_shake((x, y), times, half_period),
            PictureEffect::Blink {
                color,
                interval,
                auto_flash,
            } => {
                self.blink = Blink {
                    color,
                    interval,
                    phase: 0,
                    auto_flash,
                };
            }
            PictureEffect::AutoPattern {
                first,
                last,
                interval,
                mode,
            } => return self.start_auto_pattern(first, last, interval, mode),
            PictureEffect::AutoScale {
                x,
                y,
                half_period,
                rest,
            } => self.auto_scale = AutoScale::new((x, y), half_period, rest),
            PictureEffect::Zoom {
                x,
                y,
                percent,
                duration,
            } => self.zoom.restart((x, y), percent, duration),
            PictureEffect::RelPos { x, y, duration } => {
                self.rel_pos.0.restart(x, duration);
                self.rel_pos.1.restart(y, duration);
            }
            PictureEffect::RelZoom { x, y, duration } => {
                self.rel_zoom.0.restart(x, duration);
                self.rel_zoom.1.restart(y, duration);
            }
            PictureEffect::RelAngle { angle, duration } => self.rel_angle.restart(angle, duration),
            PictureEffect::RelOpacity { opacity, duration } => {
                self.rel_opacity.restart(opacity, duration);
            }
            PictureEffect::ResetEffects => *self = Self::default(),
            PictureEffect::VideoSpeed(percent) => {
                self.video.playback = VideoPlayback {
                    playing: percent > 0,
                    speed_pct: percent.max(0),
                    ..self.video.playback
                };
            }
            PictureEffect::VideoSeek(ms) => self.video.pending_seek_ms = Some(ms.max(0)),
            PictureEffect::VideoVolume(percent) => {
                self.video.playback.volume_pct = percent.clamp(0, 100);
            }
            // Set on the picture by [`crate::picture::Pictures`].
            PictureEffect::ZOrder(_)
            | PictureEffect::Filter(_)
            | PictureEffect::ResetFilters
            | PictureEffect::IdCopy { .. } => {}
            // Understood, not modelled (see the variants).
            PictureEffect::NoOp | PictureEffect::Extended { .. } => {}
        }
        None
    }

    /// Eases each color channel from its current value to `color`.
    fn adjust_color(&mut self, color: [i32; 3], duration: u32) {
        for (ease, to) in self.color.iter_mut().zip(color) {
            ease.from = ease.current().clamp(0, MAX_CHANNEL);
            *ease = Ease {
                from: ease.from,
                to,
                remaining: duration,
                duration,
            };
        }
    }

    /// Starts a shake; a half period of 0 counts as 1.
    fn start_shake(&mut self, amplitude: (i32, i32), times: i32, half_period: u32) {
        let half_period = half_period.max(1);
        self.shake = Shake {
            amplitude,
            times,
            half_period,
            timer: half_period.saturating_mul(2),
        };
    }

    /// Starts or stops the pattern switch. Returns the pattern to write into
    /// the picture's own, as [`Self::apply`] does.
    fn start_auto_pattern(
        &mut self,
        first: i32,
        last: i32,
        interval: u32,
        mode: PatternMode,
    ) -> Option<i32> {
        // An interval of 0 stops the switch: the picture shows its own pattern
        // again, not the first cell of the range.
        self.auto_pattern =
            (interval > 0).then(|| AutoPatternState::new(first, last, interval, mode));
        self.auto_pattern
            .as_ref()
            .and_then(AutoPatternState::written_pattern)
    }

    /// Advances one frame. Every countdown drops by one whatever the frame
    /// step: the durations were divided by it when the effect was set up
    /// (spec 21.4).
    ///
    /// Returns the pattern to write into the picture's own, when a One pattern
    /// switch stepped this frame. The switch ends on reaching its last pattern,
    /// which the picture then keeps.
    pub fn tick(&mut self) -> Option<i32> {
        self.flash_remaining = self.flash_remaining.saturating_sub(1);
        self.color.iter_mut().for_each(Ease::tick);
        self.shift.0.tick();
        self.shift.1.tick();
        self.shake.tick();
        self.blink.tick();
        let written = self.tick_auto_pattern();
        self.auto_scale.tick();
        self.zoom.tick();
        self.rel_pos.0.tick();
        self.rel_pos.1.tick();
        self.rel_zoom.0.tick();
        self.rel_zoom.1.tick();
        self.rel_angle.tick();
        self.rel_opacity.tick();
        written
    }

    /// [`Self::tick`] of the pattern switch: one that finishes this frame is
    /// dropped.
    fn tick_auto_pattern(&mut self) -> Option<i32> {
        let auto = self.auto_pattern.as_mut()?;
        // A savestate may hold a finished switch from before the write-back: it
        // stays, still showing its last pattern.
        let running = auto.interval > 0;
        let written = auto.tick();
        if running && auto.interval == 0 {
            self.auto_pattern = None;
        }
        written
    }

    /// The pattern an auto switch shows, or `None` when the picture has
    /// none running and shows its own. The original step writes the picture's
    /// pattern only for One ([`Self::tick`]), which therefore keeps its last
    /// pattern once done; Loop and Round Trip leave the picture's pattern
    /// alone, and the draw is taken to read the switch's own pattern while any
    /// of the three runs **`INFERRED,`**.
    pub fn pattern(&self) -> Option<i32> {
        self.auto_pattern.map(|auto| auto.current)
    }

    /// Pixels to draw the picture away from its position: shift, shake and
    /// the relative position.
    pub fn offset(&self) -> (i32, i32) {
        let (shake_x, shake_y) = self.shake.offset();
        (
            self.shift
                .0
                .current()
                .saturating_add(shake_x)
                .saturating_add(self.rel_pos.0.current()),
            self.shift
                .1
                .current()
                .saturating_add(shake_y)
                .saturating_add(self.rel_pos.1.current()),
        )
    }

    /// The relative zoom (type 12) in percent, horizontal then vertical;
    /// `(100, 100)` when none runs.
    pub fn rel_zoom(&self) -> (i32, i32) {
        (self.rel_zoom.0.current(), self.rel_zoom.1.current())
    }

    /// The angle (type 13), in tenths of a degree, added to the picture's own.
    pub fn angle_delta(&self) -> i32 {
        self.rel_angle.current()
    }

    /// The opacity (type 14) added to the picture's own, before the draw
    /// clamps it to `0..=255`.
    pub fn opacity_delta(&self) -> i32 {
        self.rel_opacity.current()
    }

    /// Signed red, green, blue offsets on the `0..=255` scale: flash, then
    /// color, then blink, each sum truncated toward 0, in Game.exe's order
    /// of operations (so a full step of +100 gives 509, not 510).
    pub fn tint(&self) -> [i32; 3] {
        let mut tint = [0; 3];
        let channels = self
            .flash_color
            .into_iter()
            .zip(self.color)
            .zip(self.blink.color);
        for (out, ((flash_color, ease), blink_color)) in tint.iter_mut().zip(channels) {
            *out = self.channel_tint(flash_color, &ease, blink_color);
        }
        tint
    }

    /// One channel of [`Self::tint`]: its flash target, its color ease and
    /// its blink target.
    fn channel_tint(&self, flash_color: i32, color: &Ease, blink_color: i32) -> i32 {
        let flash = if self.flash_remaining > 0 {
            truncate(
                scaled(f64::from(flash_color.wrapping_sub(NEUTRAL)))
                    * f64::from(self.flash_remaining)
                    / f64::from(self.flash_duration.max(1)),
            )
        } else {
            0
        };
        let color = truncate(scaled(color.current_f32()) + f64::from(flash));
        if self.blink.interval > 0 {
            let blink = scaled(f64::from(blink_color.wrapping_sub(NEUTRAL)))
                * self.blink.share_numerator()
                / f64::from(self.blink.interval);
            truncate(blink + f64::from(color))
        } else {
            color
        }
    }

    /// Percent points the auto scale adds to the picture's horizontal and
    /// vertical zoom (100 is natural size), `(0.0, 0.0)` when it is not
    /// swelling.
    pub fn zoom_delta(&self) -> (f64, f64) {
        self.auto_scale.delta()
    }

    /// The zoom about a screen point to draw the picture with, `None` when
    /// it has none.
    pub fn zoom(&self) -> Option<ZoomLook> {
        self.zoom.look()
    }

    /// True while a blink effect (type 5 or 6) runs: a host that looks for the
    /// picture a script screen highlights can tell it by this.
    pub fn is_blinking(&self) -> bool {
        self.blink.interval != 0
    }

    /// True when nothing changes how the picture is drawn.
    pub fn is_idle(&self) -> bool {
        self.offset() == (0, 0)
            && self.tint() == [0; 3]
            && self.zoom_delta() == (0.0, 0.0)
            && self.zoom().is_none_or(|zoom| zoom.percent == NEUTRAL)
            && self.rel_zoom() == (NEUTRAL, NEUTRAL)
            && self.angle_delta() == 0
            && self.opacity_delta() == 0
    }
}

crate::savestate::codec::persist_enum!(PatternMode {
    0 => Once {},
    1 => Loop {},
    2 => RoundTrip {},
});
crate::savestate::codec::persist_enum!(PictureEffect {
    0 => Flash { color, duration },
    1 => AdjustColor { color, duration },
    2 => Shift { x, y, duration },
    3 => Shake { x, y, times, half_period },
    4 => Blink { color, interval, auto_flash },
    5 => AutoScale { x, y, half_period, rest },
    6 => Zoom { x, y, percent, duration },
    7 => AutoPattern { first, last, interval, mode },
    8 => ZOrder(z),
    9 => RelPos { x, y, duration },
    10 => RelZoom { x, y, duration },
    11 => RelAngle { angle, duration },
    12 => RelOpacity { opacity, duration },
    13 => ResetEffects {},
    14 => NoOp {},
    15 => Extended { kind, value, duration },
    16 => Filter(filter),
    17 => ResetFilters {},
    18 => VideoSpeed(percent),
    19 => VideoSeek(ms),
    20 => VideoVolume(percent),
    21 => IdCopy { source, remove_source },
});
crate::savestate::codec::persist_enum!(PictureFilter {
    0 => HsbRelative { hue, saturation, brightness },
    1 => HsbAbsolute { hue, saturation, brightness },
    2 => Gauss { strength },
    3 => Invert {},
    4 => Level { before_min, before_max, after_min, after_max },
});
crate::savestate::codec::persist_struct!(Ease {
    from,
    to,
    remaining,
    duration
});
crate::savestate::codec::persist_struct!(Shake {
    amplitude,
    times,
    half_period,
    timer
});
crate::savestate::codec::persist_struct!(Blink {
    color,
    interval,
    phase,
    auto_flash
});
crate::savestate::codec::persist_struct!(AutoPatternState {
    first,
    last,
    countdown,
    interval,
    mode,
    current
});
crate::savestate::codec::persist_struct!(AutoScale {
    amplitude,
    half,
    rest,
    counter
});
crate::savestate::codec::persist_struct!(Zoom {
    centre,
    percent,
    from_centre,
    from_percent,
    duration,
    remaining
});
crate::savestate::codec::persist_struct!(PictureEffects {
    flash_color,
    flash_remaining,
    flash_duration,
    color,
    shift,
    shake,
    blink,
    auto_pattern,
    auto_scale,
    zoom,
    rel_pos,
    rel_zoom,
    rel_angle,
    rel_opacity
} skip { video });

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn color(r: i32, g: i32, b: i32) -> [i32; 3] {
        [r, g, b].map(PictureEffect::channel)
    }

    #[test]
    fn channels_halve_and_center_on_100() {
        assert_eq!(color(-100, 0, 200), [50, 100, 200]);
        assert_eq!(color(-300, 1, 999), [0, 100, 200]);
        assert_eq!(PictureEffect::channel(-1), 100, "rounded toward 0");
    }

    #[test]
    fn shift_sets_the_offset_or_eases_to_it() {
        let mut effects = PictureEffects::default();
        assert!(effects.is_idle());
        // The Ally Box places its pieces with instant shifts.
        effects.apply(PictureEffect::Shift {
            x: 40,
            y: -8,
            duration: 0,
        });
        assert_eq!(effects.offset(), (40, -8));
        // A timed shift starts from the current offset: final values, not
        // steps.
        effects.apply(PictureEffect::Shift {
            x: 0,
            y: 0,
            duration: 4,
        });
        assert_eq!(effects.offset(), (40, -8));
        let mut xs = Vec::new();
        for _ in 0..5 {
            effects.tick();
            xs.push(effects.offset().0);
        }
        assert_eq!(xs, [30, 20, 10, 0, 0]);
    }

    #[test]
    fn adjust_color_lasts_and_flash_fades() {
        let mut effects = PictureEffects::default();
        // "Erase every cursor's color": all channels to 50.
        effects.apply(PictureEffect::AdjustColor {
            color: color(-100, -100, -100),
            duration: 0,
        });
        // Game.exe's 2.55 lands just short of the full step.
        assert_eq!(effects.tint(), [-254; 3]);
        effects.tick();
        assert_eq!(effects.tint(), [-254; 3], "lasts");
        effects.apply(PictureEffect::AdjustColor {
            color: color(0, 0, 0),
            duration: 2,
        });
        effects.tick();
        assert_eq!(effects.tint(), [-127; 3]);
        effects.tick();
        assert_eq!(effects.tint(), [0; 3]);
        // A red damage flash: full at once, gone after its frames.
        effects.apply(PictureEffect::Flash {
            color: color(200, -100, -100),
            duration: 2,
        });
        assert_eq!(effects.tint(), [509, -254, -254]);
        effects.tick();
        assert_eq!(effects.tint(), [254, -127, -127]);
        effects.tick();
        assert_eq!(effects.tint(), [0; 3]);
    }

    #[test]
    fn color_changes_and_flashes_count_down_one_per_frame() {
        // one count per frame; the setup already divided the duration.
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::AdjustColor {
            color: color(-100, -100, -100),
            duration: 4,
        });
        effects.tick();
        effects.tick();
        assert_eq!(effects.tint(), [-127; 3], "halfway after two frames");
        effects.tick();
        effects.tick();
        assert_eq!(effects.tint(), [-254; 3]);
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::Flash {
            color: color(200, -100, -100),
            duration: 4,
        });
        effects.tick();
        effects.tick();
        assert_eq!(effects.tint(), [254, -127, -127]);
        effects.tick();
        effects.tick();
        assert_eq!(effects.tint(), [0; 3]);
        // Overshooting the frames left settles at the end.
        effects.apply(PictureEffect::Flash {
            color: color(200, -100, -100),
            duration: 1,
        });
        for _ in 0..60 {
            effects.tick();
        }
        assert_eq!(effects.tint(), [0; 3]);
    }

    #[test]
    fn blink_a_swings_and_blink_b_fades() {
        let white = color(100, 100, 100);
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::Blink {
            color: white,
            interval: 2,
            auto_flash: false,
        });
        let mut reds = vec![effects.tint()[0]];
        for _ in 0..4 {
            effects.tick();
            reds.push(effects.tint()[0]);
        }
        assert_eq!(reds, [254, 127, 0, 127, 254]);
        effects.apply(PictureEffect::Blink {
            color: white,
            interval: 2,
            auto_flash: true,
        });
        let mut reds = vec![effects.tint()[0]];
        for _ in 0..2 {
            effects.tick();
            reds.push(effects.tint()[0]);
        }
        assert_eq!(reds, [254, 127, 254]);
        // Interval 0 stops ("blinking off").
        effects.apply(PictureEffect::Blink {
            color: [NEUTRAL; 3],
            interval: 0,
            auto_flash: false,
        });
        assert!(effects.is_idle());
    }

    #[test]
    fn a_picture_is_blinking_from_a_blink_until_its_interval_is_0() {
        let mut effects = PictureEffects::default();
        assert!(!effects.is_blinking());
        let blink = |interval| PictureEffect::Blink {
            color: color(150, 150, 150),
            interval,
            auto_flash: false,
        };
        effects.apply(blink(15));
        assert!(effects.is_blinking());
        effects.apply(blink(0));
        assert!(!effects.is_blinking());
    }

    #[test]
    fn shake_swings_out_and_back_alternating_sides() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::Shake {
            x: 4,
            y: 0,
            times: 2,
            half_period: 2,
        });
        let mut xs = vec![effects.offset().0];
        for _ in 0..9 {
            effects.tick();
            xs.push(effects.offset().0);
        }
        // Two half swings of 4 frames; an even count swings negative
        // (`(times & 1) * 2 - 1`), then the other side.
        assert_eq!(xs, [0, -2, -4, -2, 0, 2, 4, 2, 0, 0]);
    }

    #[test]
    fn endless_shake_keeps_going() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::Shake {
            x: 0,
            y: 1,
            times: 999_999,
            half_period: 1,
        });
        for _ in 0..1_000 {
            effects.tick();
        }
        assert!(effects.shake.times >= 999_998);
    }

    /// The displayed pattern after the setter and each of `ticks` steps.
    fn patterns(effects: &mut PictureEffects, ticks: usize) -> Vec<Option<i32>> {
        let mut seen = vec![effects.pattern()];
        for _ in 0..ticks {
            effects.tick();
            seen.push(effects.pattern());
        }
        seen
    }

    /// [`patterns`] as a picture whose own pattern is `own` shows them: it keeps
    /// what a One switch writes, and shows it when no switch runs.
    fn shown(
        effects: &mut PictureEffects,
        own: &mut i32,
        effect: PictureEffect,
        ticks: usize,
    ) -> Vec<i32> {
        *own = effects.apply(effect).unwrap_or(*own);
        let mut seen = vec![effects.pattern().unwrap_or(*own)];
        for _ in 0..ticks {
            *own = effects.tick().unwrap_or(*own);
            seen.push(effects.pattern().unwrap_or(*own));
        }
        seen
    }

    fn auto_pattern(first: i32, last: i32, interval: u32, mode: PatternMode) -> PictureEffect {
        PictureEffect::AutoPattern {
            first,
            last,
            interval,
            mode,
        }
    }

    #[test]
    fn a_picture_without_auto_pattern_leaves_the_pattern_to_the_picture() {
        let mut effects = PictureEffects::default();
        assert_eq!(patterns(&mut effects, 2), [None; 3]);
    }

    #[test]
    fn auto_pattern_once_stops_at_the_last_pattern() {
        // The UTF-8 3.x game's TV: `290 [128, 2, -1510, -1510, 1, 4, 0]`.
        let (mut effects, mut own) = (PictureEffects::default(), 7);
        let once = auto_pattern(1, 4, 2, PatternMode::Once);
        assert_eq!(
            shown(&mut effects, &mut own, once, 10),
            [1, 1, 2, 2, 3, 3, 4, 4, 4, 4, 4]
        );
        assert_eq!(own, 4, "the picture keeps the last pattern");
        assert_eq!(effects.pattern(), None, "the finished switch is dropped");
    }

    #[test]
    fn only_a_once_switch_writes_the_picture_pattern() {
        for mode in [PatternMode::Loop, PatternMode::RoundTrip] {
            let mut effects = PictureEffects::default();
            assert_eq!(effects.apply(auto_pattern(1, 3, 1, mode)), None);
            assert!((0..8).all(|_| effects.tick().is_none()), "{mode:?}");
        }
        let mut effects = PictureEffects::default();
        assert_eq!(
            effects.apply(auto_pattern(1, 3, 1, PatternMode::Once)),
            Some(1)
        );
        let written: Vec<_> = (0..4).map(|_| effects.tick()).collect();
        assert_eq!(written, [Some(2), Some(3), None, None]);
    }

    #[test]
    fn auto_pattern_with_an_interval_of_0_stops_the_switch() {
        // A mouth animation: a 290 with interval 0 gives the picture its
        // own pattern back instead of cell `first`.
        let mut effects = PictureEffects::default();
        effects.apply(auto_pattern(3, 3, 0, PatternMode::Loop));
        assert_eq!(patterns(&mut effects, 2), [None; 3]);
        effects.apply(auto_pattern(1, 4, 1, PatternMode::Loop));
        assert_eq!(patterns(&mut effects, 1), [1, 2].map(Some));
        effects.apply(auto_pattern(1, 4, 0, PatternMode::Loop));
        assert_eq!(patterns(&mut effects, 2), [None; 3]);
    }

    #[test]
    fn auto_pattern_loop_wraps_from_the_last_to_the_first() {
        // The UTF-8 3.x game's TV: `290 [144, 5, -1520, -1520, 1, 4, 0]`.
        let mut effects = PictureEffects::default();
        effects.apply(auto_pattern(1, 4, 1, PatternMode::Loop));
        assert_eq!(
            patterns(&mut effects, 9),
            [1, 2, 3, 4, 1, 2, 3, 4, 1, 2].map(Some)
        );
        effects.apply(auto_pattern(1, 4, 5, PatternMode::Loop));
        let seen = patterns(&mut effects, 25);
        assert_eq!(seen[..5], [Some(1); 5]);
        assert_eq!(seen[5], Some(2), "the pattern changes every 5th frame");
        assert_eq!(seen[20], Some(1), "back at the first after 4 intervals");
    }

    #[test]
    fn auto_pattern_round_trip_bounces_without_repeating_the_ends() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_pattern(1, 3, 1, PatternMode::RoundTrip));
        assert_eq!(
            patterns(&mut effects, 9),
            [1, 2, 3, 2, 1, 2, 3, 2, 1, 2].map(Some)
        );
    }

    #[test]
    fn auto_pattern_counts_down_from_first_to_last() {
        let (mut effects, mut own) = (PictureEffects::default(), 7);
        let once = auto_pattern(3, 1, 1, PatternMode::Once);
        assert_eq!(shown(&mut effects, &mut own, once, 4), [3, 2, 1, 1, 1]);
        effects.apply(auto_pattern(3, 1, 1, PatternMode::RoundTrip));
        assert_eq!(patterns(&mut effects, 5), [3, 2, 1, 2, 3, 2].map(Some));
    }

    #[test]
    fn auto_pattern_of_one_pattern_stays_put_and_no_interval_stops_it() {
        let (mut effects, mut own) = (PictureEffects::default(), 7);
        for mode in [PatternMode::Once, PatternMode::Loop, PatternMode::RoundTrip] {
            let one = auto_pattern(2, 2, 1, mode);
            assert_eq!(shown(&mut effects, &mut own, one, 3), [2; 4], "{mode:?}");
        }
        // An interval of 0 stops the switch: the picture's own pattern shows (Game.exe
        // draws the picture when no effect runs).
        effects.apply(auto_pattern(1, 4, 0, PatternMode::Loop));
        assert_eq!(patterns(&mut effects, 3), [None; 4]);
    }

    #[test]
    fn auto_pattern_is_not_part_of_the_look_so_it_does_not_tint_or_shift() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_pattern(1, 4, 1, PatternMode::Loop));
        assert!(effects.is_idle());
    }

    fn auto_scale(x: i32, y: i32, half_period: u32, rest: i32) -> PictureEffect {
        PictureEffect::AutoScale {
            x,
            y,
            half_period,
            rest,
        }
    }

    /// The horizontal zoom delta after the setter and each of `ticks` frames.
    fn deltas(effects: &mut PictureEffects, ticks: usize) -> Vec<f64> {
        let mut seen = vec![effects.zoom_delta().0];
        for _ in 0..ticks {
            effects.tick();
            seen.push(effects.zoom_delta().0);
        }
        seen
    }

    #[test]
    fn a_picture_without_auto_scale_has_no_zoom_delta() {
        let mut effects = PictureEffects::default();
        assert_eq!(effects.zoom_delta(), (0.0, 0.0));
        effects.tick();
        assert_eq!(effects.zoom_delta(), (0.0, 0.0));
    }

    #[test]
    fn auto_scale_pulses_out_and_back_then_rests() {
        // The click-move marker: `290 [112, 10, 1600090, 1600090, 12, 12, 2]`.
        let mut effects = PictureEffects::default();
        effects.apply(auto_scale(12, 12, 10, 2));
        let seen = deltas(&mut effects, 44);
        // Counter 20 (nothing), 10 (the peak), 0 (back to nothing), -1
        // (resting), then 20 again.
        assert_eq!(seen[0], 0.0);
        assert_eq!(seen[5], 6.0);
        assert_eq!(seen[10], 12.0);
        assert_eq!(seen[15], 6.0);
        assert_eq!(seen[20], 0.0);
        assert_eq!(seen[21], 0.0, "counter -1 is not drawn");
        assert_eq!(seen[22], 0.0, "reset to 20");
        assert_eq!(seen[23], 1.2000000476837158, "19 steps of 12/10 in f32");
        assert_eq!(seen[32], 12.0, "a period of 22 frames");
        assert_eq!(seen[10..=21], seen[32..=43]);
    }

    #[test]
    fn auto_scale_without_rest_never_draws_counter_zero() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_scale(8, 8, 2, 0));
        // Counters 4, 3, 2, 1, then the decrement reaches 0 and resets to 4.
        assert_eq!(
            deltas(&mut effects, 8),
            [0.0, 4.0, 8.0, 4.0, 0.0, 4.0, 8.0, 4.0, 0.0]
        );
    }

    #[test]
    fn auto_scale_scales_each_axis_by_its_own_amplitude() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_scale(12, -6, 10, 2));
        for _ in 0..10 {
            effects.tick();
        }
        assert_eq!(effects.zoom_delta(), (12.0, -6.0));
    }

    #[test]
    fn auto_scale_of_zero_duration_stops() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_scale(12, 12, 10, 2));
        for _ in 0..10 {
            effects.tick();
        }
        assert_eq!(effects.zoom_delta().0, 12.0);
        effects.apply(auto_scale(12, 12, 0, 2));
        assert_eq!(effects.zoom_delta(), (0.0, 0.0));
        effects.tick();
        assert_eq!(effects.zoom_delta(), (0.0, 0.0));
        assert!(effects.is_idle());
    }

    #[test]
    fn a_second_auto_scale_restarts_the_counter_and_replaces_the_amplitudes() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_scale(12, 12, 10, 2));
        for _ in 0..7 {
            effects.tick();
        }
        effects.apply(auto_scale(4, 2, 4, 0));
        assert_eq!(effects.zoom_delta(), (0.0, 0.0), "counter back at 8");
        for _ in 0..4 {
            effects.tick();
        }
        assert_eq!(effects.zoom_delta(), (4.0, 2.0));
    }

    #[test]
    fn auto_scale_counts_one_per_frame_whatever_the_frame_step() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_scale(12, 12, 10, 2));
        for _ in 0..10 {
            effects.tick();
        }
        assert_eq!(effects.zoom_delta().0, 12.0, "10 ticks, 10 counts");
    }

    #[test]
    fn a_pulsing_picture_is_not_idle() {
        let mut effects = PictureEffects::default();
        effects.apply(auto_scale(12, 12, 10, 2));
        assert!(effects.is_idle(), "at the foot of the pulse");
        for _ in 0..10 {
            effects.tick();
        }
        assert!(!effects.is_idle());
    }

    fn zoom(x: i32, y: i32, percent: i32, duration: u32) -> PictureEffect {
        PictureEffect::Zoom {
            x,
            y,
            percent,
            duration,
        }
    }

    fn look((x, y): (i32, i32), percent: i32) -> Option<ZoomLook> {
        Some(ZoomLook {
            centre: (x, y),
            percent,
        })
    }

    #[test]
    fn a_picture_without_a_zoom_shows_none() {
        let mut effects = PictureEffects::default();
        assert_eq!(effects.zoom(), None);
        effects.tick();
        assert_eq!(effects.zoom(), None);
    }

    #[test]
    fn a_zoom_from_natural_size_grows_about_its_own_centre() {
        let mut effects = PictureEffects::default();
        effects.apply(zoom(50, 60, 200, 4));
        let mut seen = vec![effects.zoom()];
        for _ in 0..5 {
            effects.tick();
            seen.push(effects.zoom());
        }
        let centre = (50, 60);
        assert_eq!(
            seen,
            [
                look(centre, 100),
                look(centre, 125),
                look(centre, 150),
                look(centre, 175),
                look(centre, 200),
                look(centre, 200),
            ]
        );
    }

    #[test]
    fn a_zoom_moves_its_centre_and_percent_in_a_straight_line() {
        let mut effects = PictureEffects::default();
        effects.apply(zoom(100, 40, 200, 0));
        assert_eq!(effects.zoom(), look((100, 40), 200), "at once");
        // From a zoomed look the centre does not jump to the new one.
        effects.apply(zoom(300, 200, 400, 4));
        let mut seen = vec![effects.zoom()];
        for _ in 0..4 {
            effects.tick();
            seen.push(effects.zoom());
        }
        assert_eq!(
            seen,
            [
                look((100, 40), 200),
                look((150, 80), 250),
                look((200, 120), 300),
                look((250, 160), 350),
                look((300, 200), 400),
            ]
        );
    }

    #[test]
    fn a_second_zoom_continues_from_the_look_of_the_first_half_way() {
        let mut effects = PictureEffects::default();
        effects.apply(zoom(100, 100, 200, 4));
        effects.tick();
        effects.tick();
        assert_eq!(effects.zoom(), look((100, 100), 150));
        effects.apply(zoom(300, 100, 300, 4));
        assert_eq!(effects.zoom(), look((100, 100), 150), "no jump");
        effects.tick();
        effects.tick();
        assert_eq!(effects.zoom(), look((200, 100), 225));
        for _ in 0..2 {
            effects.tick();
        }
        assert_eq!(effects.zoom(), look((300, 100), 300));
    }

    #[test]
    fn a_zoom_of_zero_frames_applies_at_once_and_stays() {
        let mut effects = PictureEffects::default();
        effects.apply(zoom(10, 20, 150, 0));
        assert_eq!(effects.zoom(), look((10, 20), 150));
        effects.tick();
        assert_eq!(effects.zoom(), look((10, 20), 150));
        // And back to natural size at once: the zoom stays "active" (its
        // start percent is still 150) but draws as nothing.
        effects.apply(zoom(10, 20, 100, 0));
        assert_eq!(effects.zoom(), look((10, 20), 100));
        assert!(effects.is_idle());
    }

    #[test]
    fn zooming_back_to_natural_size_ends_idle() {
        let mut effects = PictureEffects::default();
        effects.apply(zoom(10, 20, 200, 0));
        assert!(!effects.is_idle());
        effects.apply(zoom(10, 20, 100, 2));
        effects.tick();
        assert_eq!(effects.zoom(), look((10, 20), 150));
        effects.tick();
        assert_eq!(effects.zoom(), None);
        assert!(effects.is_idle());
    }

    #[test]
    fn relative_effects_start_neutral() {
        let effects = PictureEffects::default();
        assert_eq!(effects.rel_zoom(), (100, 100));
        assert_eq!((effects.angle_delta(), effects.opacity_delta()), (0, 0));
        assert!(effects.is_idle());
    }

    #[test]
    fn a_relative_opacity_of_zero_frames_applies_at_once() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::RelOpacity {
            opacity: -255,
            duration: 0,
        });
        assert_eq!(effects.opacity_delta(), -255);
        assert!(!effects.is_idle());
    }

    #[test]
    fn relative_effects_ease_to_their_values() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::RelOpacity {
            opacity: -100,
            duration: 4,
        });
        effects.apply(PictureEffect::RelAngle {
            angle: 900,
            duration: 4,
        });
        effects.apply(PictureEffect::RelZoom {
            x: 200,
            y: 50,
            duration: 2,
        });
        effects.apply(PictureEffect::RelPos {
            x: 40,
            y: -20,
            duration: 4,
        });
        assert_eq!(effects.opacity_delta(), 0);
        assert_eq!(effects.rel_zoom(), (100, 100));
        effects.tick();
        effects.tick();
        assert_eq!(effects.opacity_delta(), -50);
        assert_eq!(effects.angle_delta(), 450);
        assert_eq!(effects.rel_zoom(), (200, 50), "two frames of two");
        assert_eq!(effects.offset(), (20, -10));
        effects.tick();
        effects.tick();
        assert_eq!(effects.opacity_delta(), -100);
        assert_eq!(effects.angle_delta(), 900);
        assert_eq!(effects.offset(), (40, -20));
    }

    #[test]
    fn a_relative_position_adds_to_the_shift() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::Shift {
            x: 5,
            y: 6,
            duration: 0,
        });
        effects.apply(PictureEffect::RelPos {
            x: 10,
            y: 20,
            duration: 0,
        });
        assert_eq!(effects.offset(), (15, 26));
    }

    #[test]
    fn a_second_relative_effect_continues_from_the_first_half_way() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::RelAngle {
            angle: 100,
            duration: 2,
        });
        effects.tick();
        assert_eq!(effects.angle_delta(), 50);
        effects.apply(PictureEffect::RelAngle {
            angle: 0,
            duration: 2,
        });
        assert_eq!(effects.angle_delta(), 50);
        effects.tick();
        assert_eq!(effects.angle_delta(), 25);
    }

    #[test]
    fn resetting_effects_restores_every_effect() {
        let mut effects = PictureEffects::default();
        for effect in [
            PictureEffect::Flash {
                color: [200, 100, 100],
                duration: 9,
            },
            PictureEffect::AdjustColor {
                color: [200, 0, 100],
                duration: 0,
            },
            PictureEffect::Shift {
                x: 5,
                y: 6,
                duration: 0,
            },
            PictureEffect::Shake {
                x: 3,
                y: 3,
                times: 8,
                half_period: 2,
            },
            PictureEffect::Blink {
                color: [200, 200, 200],
                interval: 4,
                auto_flash: false,
            },
            PictureEffect::RelPos {
                x: 1,
                y: 2,
                duration: 0,
            },
            PictureEffect::RelZoom {
                x: 150,
                y: 120,
                duration: 0,
            },
            PictureEffect::RelAngle {
                angle: 450,
                duration: 0,
            },
            PictureEffect::RelOpacity {
                opacity: -255,
                duration: 0,
            },
        ] {
            effects.apply(effect);
        }
        effects.tick();
        assert!(!effects.is_idle());
        assert!(effects.is_blinking());
        effects.apply(PictureEffect::ResetEffects);
        assert_eq!(effects, PictureEffects::default());
        assert!(effects.is_idle());
        assert!(!effects.is_blinking());
        assert_eq!(effects.opacity_delta(), 0);
        assert_eq!(effects.rel_zoom(), (100, 100));
    }

    #[test]
    fn video_playback_starts_playing_at_full_speed_and_volume() {
        let effects = PictureEffects::default();
        assert_eq!(
            effects.video_playback_state(),
            VideoPlayback {
                playing: true,
                speed_pct: 100,
                volume_pct: 100,
            }
        );
        let mut effects = effects;
        assert_eq!(effects.take_video_seek_ms(), None);
        assert!(effects.is_idle());
    }

    #[test]
    fn video_speed_pauses_at_zero_or_less_and_resumes_above() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::VideoSpeed(0));
        let paused = effects.video_playback_state();
        assert_eq!((paused.playing, paused.speed_pct), (false, 0));
        effects.apply(PictureEffect::VideoSpeed(100));
        let resumed = effects.video_playback_state();
        assert_eq!((resumed.playing, resumed.speed_pct), (true, 100));
        effects.apply(PictureEffect::VideoSpeed(-40));
        let negative = effects.video_playback_state();
        assert_eq!((negative.playing, negative.speed_pct), (false, 0));
        for speed in [150, 200, 300] {
            effects.apply(PictureEffect::VideoSpeed(speed));
            let state = effects.video_playback_state();
            assert_eq!((state.playing, state.speed_pct), (true, speed));
        }
        assert!(effects.is_idle());
    }

    #[test]
    fn video_seek_is_recorded_once_and_clamped_to_zero() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::VideoSeek(2500));
        assert_eq!(effects.take_video_seek_ms(), Some(2500));
        assert_eq!(effects.take_video_seek_ms(), None);
        effects.apply(PictureEffect::VideoSeek(-7));
        assert_eq!(effects.take_video_seek_ms(), Some(0));
        effects.apply(PictureEffect::VideoSeek(100));
        effects.apply(PictureEffect::VideoSeek(900));
        assert_eq!(effects.take_video_seek_ms(), Some(900));
    }

    #[test]
    fn video_volume_is_clamped_to_zero_to_one_hundred() {
        let mut effects = PictureEffects::default();
        for (given, kept) in [(40, 40), (150, 100), (-5, 0), (0, 0), (100, 100)] {
            effects.apply(PictureEffect::VideoVolume(given));
            assert_eq!(effects.video_playback_state().volume_pct, kept);
        }
    }

    #[test]
    fn reset_effects_and_a_new_picture_restore_the_video_defaults() {
        let mut effects = PictureEffects::default();
        effects.apply(PictureEffect::VideoSpeed(0));
        effects.apply(PictureEffect::VideoSeek(500));
        effects.apply(PictureEffect::VideoVolume(10));
        effects.apply(PictureEffect::ResetEffects);
        assert_eq!(effects, PictureEffects::default());
        effects.apply(PictureEffect::VideoSpeed(300));
        effects.apply(PictureEffect::VideoSeek(500));
        effects.apply(PictureEffect::VideoVolume(10));
        effects.reset_video_playback();
        assert_eq!(effects, PictureEffects::default());
    }

    #[test]
    fn video_state_is_not_saved_with_the_effects() {
        use crate::savestate::codec::{Persist, Reader, Writer};
        let mut effects = PictureEffects::default();
        let neutral = {
            let mut w = Writer::new();
            effects.save(&mut w);
            w.into_bytes()
        };
        effects.apply(PictureEffect::VideoSpeed(0));
        effects.apply(PictureEffect::VideoVolume(3));
        let mut w = Writer::new();
        effects.save(&mut w);
        assert_eq!(w.into_bytes(), neutral);
        let loaded = PictureEffects::load(&mut Reader::new(&neutral)).unwrap();
        assert_eq!(loaded, PictureEffects::default());
    }

    #[test]
    fn a_zoom_counts_one_per_frame_whatever_the_frame_step() {
        let mut effects = PictureEffects::default();
        effects.apply(zoom(0, 0, 200, 4));
        effects.tick();
        effects.tick();
        assert_eq!(effects.zoom(), look((0, 0), 150), "two frames of four");
    }
}
