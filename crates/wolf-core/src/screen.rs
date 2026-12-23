//! Screen color tone and flash (command 151), confirmed in Game.exe (handler
//! and per-frame step), map zoom (command
//! 290, target 2, see [`MapZoom`]) and the screen shake
//! (command 280, see [`ScreenShake`]).
//!
//! A tone is one offset per channel, red, green, blue: `-255` removes the
//! channel, `0` leaves it, positive values brighten it. Command 151 gives
//! each channel as a percentage `c` (100 unchanged) and stores
//! `(c - 100) × 255 / 100`, truncated, in 16 bits. The tone changes from its
//! current value to the new one over the command's frames + 1.
//!
//! Game.exe draws the map with `DxLib`'s draw brightness set to
//! `255 + offset` (at most 255), so a darkening channel `v` becomes
//! `v × (255 + offset) / 255`. A positive offset is added to every pixel
//! drawn so far, `min(v + offset, 255)`, once over the whole map scene.
//! Pictures with positive IDs take no tone; pictures with negative IDs take
//! the brightening, and the darkening from Game.dat adjusted version 306.
//!
//! With header bit 24, "(Flash)" in the editor, command 151 flashes the
//! screen instead ([`ScreenTone::flash`]): it keeps the color
//! `(c - 100) × 255 / 100 + 255` per channel and counts the flash's frames
//! down; while frames remain, the frame fills the screen with
//! that color (each channel clamped to 0..=255, `DrawBox`)
//! alpha-blended at `remaining × 255 / total`, after
//! the map and pictures and before the message windows.
//!
//! Both live in Game.exe's screen object.
//! Each frame, after the main event and the parallel common events, its
//! step eases the tone, `current = (start - target) × remaining
//! / total + target`, before counting the frame, and counts the flash
//! down; then the frame is drawn.

/// Command 151's tone and flash, as Game.exe keeps them (16-bit fields of
/// the screen object).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenTone {
    /// Drawn now.
    current: [i16; 3],
    /// The change's target.
    target: [i16; 3],
    /// The tone when the change was given.
    start: [i16; 3],
    /// Frames left; `-1` once the change is over.
    remaining: i16,
    /// Frames of the whole change.
    total: i16,
    /// The flash's color, `255` per channel at 100 %.
    flash_color: [i16; 3],
    /// Flash frames left; drawn while above 0.
    flash_remaining: i16,
    /// Frames of the whole flash.
    flash_total: i16,
}

impl ScreenTone {
    /// The 16 fields as the save stream keeps them: 32 bytes of little-endian
    /// 16-bit words, in declaration order.
    pub fn to_raw(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        let words = [
            self.current[0],
            self.current[1],
            self.current[2],
            self.target[0],
            self.target[1],
            self.target[2],
            self.start[0],
            self.start[1],
            self.start[2],
            self.remaining,
            self.total,
            self.flash_color[0],
            self.flash_color[1],
            self.flash_color[2],
            self.flash_remaining,
            self.flash_total,
        ];
        for (pair, word) in out.as_chunks_mut::<2>().0.iter_mut().zip(words) {
            *pair = word.to_le_bytes();
        }
        out
    }

    /// The tone `bytes` hold ([`Self::to_raw`]'s layout); `None` when fewer
    /// than 32 bytes are given.
    pub fn from_raw(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.get(..32)?;
        let (pairs, _) = bytes.as_chunks::<2>();
        let mut words = pairs.iter().copied().map(i16::from_le_bytes);
        // The fields are read in declaration order, as `to_raw` writes them.
        let mut word = || words.next();
        Some(Self {
            current: [word()?, word()?, word()?],
            target: [word()?, word()?, word()?],
            start: [word()?, word()?, word()?],
            remaining: word()?,
            total: word()?,
            flash_color: [word()?, word()?, word()?],
            flash_remaining: word()?,
            flash_total: word()?,
        })
    }

    /// The offsets drawn this frame: red, green, blue.
    pub fn offsets(&self) -> [i32; 3] {
        self.current.map(i32::from)
    }

    /// True when the screen is drawn as it is.
    pub fn is_neutral(&self) -> bool {
        self.current == [0; 3]
    }

    /// Starts changing to `percent` (red, green, blue, 100 unchanged) over
    /// `frames + 1` frames, from the tone shown now (bit 24
    /// clear).
    pub fn change(&mut self, percent: [i32; 3], frames: i32) {
        self.start = self.current;
        self.target = percent.map(tone_offset);
        self.total = low16(frames).wrapping_add(1);
        self.remaining = self.total;
    }

    /// Starts a flash of `percent` (red, green, blue; 100 or more is full
    /// intensity) fading out over `frames + 1` frames (bit 24
    /// set). The tone is left as it is.
    pub fn flash(&mut self, percent: [i32; 3], frames: i32) {
        self.flash_color = percent.map(|c| tone_offset(c).wrapping_add(255));
        self.flash_total = low16(frames).wrapping_add(1);
        self.flash_remaining = self.flash_total;
    }

    /// The flash drawn this frame over the screen: its color and its alpha,
    /// or `None` when no flash shows.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "an `i16` widened to `i32` times 255 cannot overflow, and the divisor is at least 1"
    )]
    pub fn flash_overlay(&self) -> Option<([u8; 3], u8)> {
        if self.flash_remaining <= 0 {
            return None;
        }
        let color = self
            .flash_color
            .map(|c| u8::try_from(c.clamp(0, 255)).unwrap_or(u8::MAX));
        let alpha = i32::from(self.flash_remaining) * 255 / i32::from(self.flash_total).max(1);
        Some((color, u8::try_from(alpha.clamp(0, 255)).unwrap_or(u8::MAX)))
    }

    /// Advances one frame at the full 60 frames a second.
    pub fn tick(&mut self) {
        self.tick_by(1);
    }

    /// Advances one frame: the frames left drop by
    /// `frame_step`, Game.exe's divisor (`60 / fps`).
    pub fn tick_by(&mut self, frame_step: u32) {
        let step = i16::try_from(frame_step.max(1)).unwrap_or(i16::MAX);
        if self.remaining >= 0 {
            let (remaining, total) = (i32::from(self.remaining), i32::from(self.total));
            let channels = self.current.iter_mut().zip(self.start).zip(self.target);
            for ((current, start), target) in channels {
                // Game.exe divides by a zero total (frames -1) and faults;
                // the engine shows the target instead.
                #[allow(
                    clippy::arithmetic_side_effects,
                    reason = "the difference of two `i16`s widened to `i32` cannot overflow"
                )]
                let eased = (i32::from(start) - i32::from(target))
                    .checked_mul(remaining)
                    .and_then(|product| product.checked_div(total))
                    .unwrap_or(0);
                *current = low16(eased).wrapping_add(target);
            }
            self.remaining = if self.remaining == 0 {
                -1
            } else {
                self.remaining.saturating_sub(step).max(0)
            };
        }
        if self.flash_remaining > 0 {
            self.flash_remaining = self.flash_remaining.saturating_sub(step);
        }
    }
}

/// Zoom percentage of a map drawn at its own size.
pub const ZOOM_NEUTRAL: i32 = 100;

/// The map's zoom (command 290, target 2), confirmed in Game.exe: the setter
/// on the map object and the per-frame step in the
/// map update.
///
/// The map, with its characters, is drawn scaled by `zoom / 100` around a
/// fixed screen point, the center: a screen point `p` is drawn at
/// `p + (p - center) × (zoom - 100) / 100`, truncated.
///
/// A change eases from the value shown when it is given to its target:
/// each frame, before the events run, the remaining frames drop by one and
/// the shown value is `to - (to - from) × remaining / total` per field,
/// truncated; once none remain it is the target. A change of 0 frames or
/// fewer applies at once. While the zoom shown is 100, the center is not
/// eased: a change starts from its own center.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapZoom {
    /// Shown now: center x, center y, zoom percentage.
    current: [i32; 3],
    from: [i32; 3],
    to: [i32; 3],
    /// Frames left of the change.
    remaining: i32,
    /// Frames of the whole change.
    total: i32,
}

impl Default for MapZoom {
    /// The map's reset state: zoom 100 around `(0, 0)`.
    fn default() -> Self {
        let neutral = [0, 0, ZOOM_NEUTRAL];
        Self {
            current: neutral,
            from: neutral,
            to: neutral,
            remaining: 0,
            total: 0,
        }
    }
}

impl MapZoom {
    /// The state as the 11 `i32` of the map record, as Game.exe's zoom
    /// setter writes them: to x, from x, to y, from y, to zoom, from zoom (each target at the
    /// lower address), total frames, frames left, then the center x,
    /// center y and zoom shown. A neutral zoom is `[0, 0, 0, 0, 100, 100, 0, 0, 0, 0, 100]`.
    pub fn to_raw_words(&self) -> [i32; 11] {
        let (from, to, now) = (self.from, self.to, self.current);
        [
            to[0],
            from[0],
            to[1],
            from[1],
            to[2],
            from[2],
            self.total,
            self.remaining,
            now[0],
            now[1],
            now[2],
        ]
    }

    /// The state the 11 words of [`Self::to_raw_words`] hold.
    pub fn from_raw_words(words: [i32; 11]) -> Self {
        let [
            to_x,
            from_x,
            to_y,
            from_y,
            to_zoom,
            from_zoom,
            total,
            remaining,
            x,
            y,
            zoom,
        ] = words;
        Self {
            current: [x, y, zoom],
            from: [from_x, from_y, from_zoom],
            to: [to_x, to_y, to_zoom],
            remaining,
            total,
        }
    }

    /// The center drawn this frame, in screen pixels.
    pub fn center(&self) -> (i32, i32) {
        (self.current[0], self.current[1])
    }

    /// The zoom percentage drawn this frame (100 = actual size).
    pub fn percent(&self) -> i32 {
        self.current[2]
    }

    /// True when the map is drawn at its own size.
    pub fn is_neutral(&self) -> bool {
        self.percent() == ZOOM_NEUTRAL
    }

    /// Starts zooming to `percent` around `(x, y)` over `frames` frames;
    /// command 290 passes `percent` at
    /// least 1.
    pub fn change(&mut self, x: i32, y: i32, percent: i32, frames: i32) {
        // The value reached so far becomes the start of the new change.
        let reached = |to: i32, from: i32| eased(to, from, self.remaining, self.total.max(1));
        let zoom = reached(self.to[2], self.from[2]);
        self.from = if zoom == ZOOM_NEUTRAL {
            [x, y, zoom]
        } else {
            [
                reached(self.to[0], self.from[0]),
                reached(self.to[1], self.from[1]),
                zoom,
            ]
        };
        self.to = [x, y, percent];
        self.remaining = frames;
        self.total = frames;
        if frames <= 0 {
            self.current = self.to;
        }
    }

    /// Advances one frame.
    pub fn tick(&mut self) {
        if self.remaining <= 0 {
            self.current = self.to;
            return;
        }
        self.remaining = self.remaining.saturating_sub(1);
        if self.remaining <= 0 {
            self.from[2] = self.to[2];
        }
        for ((current, to), from) in self.current.iter_mut().zip(self.to).zip(self.from) {
            *current = eased(to, from, self.remaining, self.total);
        }
    }

    /// Where screen point `(x, y)` of the unzoomed map is drawn.
    pub fn project(&self, x: i32, y: i32) -> (i32, i32) {
        let [cx, cy, zoom] = self.current.map(i64::from);
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`p - c` and `zoom - 100` are differences of `i32`s widened to `i64`, and `/ 100` is a constant divisor; the product and sum wrap explicitly"
        )]
        let scale = |p: i32, c: i64| {
            let p = i64::from(p);
            i32::try_from(p.wrapping_add((p - c).wrapping_mul(zoom - 100) / 100))
                .unwrap_or(i32::MAX)
        };
        (scale(x, cx), scale(y, cy))
    }
}

/// A shake that never counts down: Game.exe leaves frame counts of
/// 100,000 or more as they are.
const ENDLESS_SHAKE: i32 = 100_000;
/// Fixed-point scale of a shake's offset: `tile size × offset / 2048`
/// pixels.
const SHAKE_UNITS_PER_TILE_PIXEL: i32 = 2048;

/// One axis of the screen shake (command 280), as Game.exe keeps it on the
/// map object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct ShakeAxis {
    /// `2^strength`.
    amplitude: i32,
    /// `2^speed`.
    speed: i32,
    /// Frames left; `frames + 1` at the start.
    remaining: i32,
    /// The offset in fixed point ([`SHAKE_UNITS_PER_TILE_PIXEL`]).
    offset: i32,
    /// `1` or `-1` while shaking; `0` before the first shake.
    direction: i32,
}

impl ShakeAxis {
    /// amplitude and speed are `pow(2.0, n)`, truncated; the
    /// direction turns positive; the offset is kept.
    fn start(&mut self, strength: i32, speed: i32, frames: i32) {
        self.amplitude = power_of_two(strength);
        self.speed = power_of_two(speed);
        self.remaining = frames.wrapping_add(1);
        self.direction = 1;
    }

    /// One frame of the zoom step (Game.exe divides the step by its frame-skip
    /// divisor, 1 at full speed, not modelled).
    fn tick(&mut self) {
        if self.remaining <= 0 && self.offset == 0 {
            return;
        }
        let step = self
            .speed
            .wrapping_mul(self.amplitude)
            .wrapping_mul(self.direction)
            .wrapping_shl(6)
            / 10;
        let moved = self.offset.wrapping_add(step);
        // On the last frame, and after a stop, the shake settles: an offset
        // that would reach or cross 0 stops at 0.
        self.offset = if self.remaining <= 1 && moved.wrapping_mul(self.offset) <= 0 {
            0
        } else {
            moved
        };
        let limit = self.amplitude.wrapping_shl(7);
        if self.offset > limit {
            self.direction = -1;
        }
        if self.offset < self.amplitude.wrapping_neg().wrapping_shl(7) {
            self.direction = 1;
        }
        if (1..ENDLESS_SHAKE).contains(&self.remaining) {
            self.remaining = self.remaining.saturating_sub(1);
        }
    }

    /// The offset in pixels for tiles of `tile_size` pixels, truncated
    /// toward 0.
    fn pixels(&self, tile_size: i32) -> i32 {
        tile_size.wrapping_mul(self.offset) / SHAKE_UNITS_PER_TILE_PIXEL
    }
}

/// `pow(2.0, n)` truncated to an integer, for `n` in `0..=15`.
fn power_of_two(n: i32) -> i32 {
    1_i32.checked_shl(n.unsigned_abs()).unwrap_or(0)
}

/// The screen shake (command 280), confirmed in Game.exe: the handler
/// the setter and the per-frame step in
/// the map update (before the map's zoom and the
/// events)..
///
/// The vertical and horizontal shakes are separate (mode 0 "Vert. Shake"
/// moves the screen up and down, mode 1 "Horz. Shake" left and right) and
/// can run together. Each axis swings its offset by `2^speed × 2^strength
/// × 64 / 10` units a frame (truncated) and turns back once beyond
/// `±2^strength × 128`; the map and its characters are drawn
/// `tile size × offset / 2048` pixels away, added to every character's screen
/// position. With 16-pixel tiles a strength of `s` reaches about `2^s`
/// pixels.
///
/// A shake lasts its frames + 1; on its last frame, and on every frame
/// after a stop (mode 2 zeroes both axes' frames but not their offsets),
/// the offset settles: a step that would reach or cross 0 leaves it at 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenShake {
    /// Mode 1's axis (offset).
    horizontal: ShakeAxis,
    /// Mode 0's axis (offset).
    vertical: ShakeAxis,
}

impl ScreenShake {
    /// Starts a vertical (`horizontal` false) or horizontal shake of
    /// `2^strength` and `2^speed` for `frames + 1` frames; the
    /// offset carries on from where it is.
    pub fn start(&mut self, horizontal: bool, strength: i32, speed: i32, frames: i32) {
        let axis = if horizontal {
            &mut self.horizontal
        } else {
            &mut self.vertical
        };
        axis.start(strength, speed, frames);
    }

    /// Mode 2: both shakes stop counting and settle back to 0.
    pub fn stop(&mut self) {
        self.horizontal.remaining = 0;
        self.vertical.remaining = 0;
    }

    /// Advances one frame.
    pub fn tick(&mut self) {
        self.horizontal.tick();
        self.vertical.tick();
    }

    /// Pixels the map and its characters are drawn away from their place,
    /// right and down, for tiles of `tile_size` pixels.
    pub fn offset(&self, tile_size: i32) -> (i32, i32) {
        (
            self.horizontal.pixels(tile_size),
            self.vertical.pixels(tile_size),
        )
    }

    /// True when nothing is shaken.
    pub fn is_still(&self) -> bool {
        self.horizontal.offset == 0 && self.vertical.offset == 0
    }
}

/// The speed that scrolls the screen at once (command 281's speed 8).
pub const SCROLL_INSTANT: i32 = 8;

/// A scroll under way: the offset moves from `from` to `to` over `frames`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScrollMotion {
    from: (i32, i32),
    to: (i32, i32),
    frames: i32,
    done: i32,
}

/// The map and view a [`ScreenScroll`] keeps the camera inside (command 281 works on the
/// map-bounded camera, `[0, map - view]` on each axis that does not wrap and whose map is
/// bigger than the view). The default bounds nothing, as before the runner knows the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScrollSpace {
    /// The nominal view's size in pixels.
    pub view: (i32, i32),
    /// The map's size in pixels.
    pub map: (i32, i32),
    /// Whether the map wraps on each axis (`loops`), which leaves the axis unbounded.
    pub loops: (bool, bool),
    /// The hero-following camera's corner in pixels, the base of an unlocked scroll.
    pub followed: (i32, i32),
}

/// The screen scroll of command 281, the camera's
/// shift from the hero (or from where a lock pinned it), in pixels.
///
/// Speeds 0..=7 scroll `2^(speed - 1)` pixels a frame (half a pixel at 0)
/// along the longer axis; 8 is instant. A lock pins the camera where it
/// stands until an unlock or a return to the hero. The shift never takes the
/// camera past the map's edges on an axis that does not wrap ([`ScrollSpace`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenScroll {
    offset: (i32, i32),
    space: ScrollSpace,
    locked: bool,
    /// The camera at the time of the lock, to the pixel (set when first
    /// read).
    anchor: Option<(i32, i32)>,
    motion: Option<ScrollMotion>,
    /// Camera positions the camera variables wrote ([`CameraWrite`]), per
    /// axis, not yet taken by a locked camera.
    placed: [Option<i32>; 2],
    /// The followed camera the last [`Self::camera`] call saw, in 1/`FIXED_ONE`
    /// pixels (transient, not saved). `None` until a call sees one.
    last_followed: Option<(i64, i64)>,
    /// The sub-pixel part of the shift, per axis in 1/`FIXED_ONE` pixels, with
    /// the sign of the offset (transient, not saved).
    frac: (i32, i32),
}

/// Fixed-point scale of the sub-pixel shift tracking.
const FIXED_ONE: i64 = 1024;

/// Moves one axis of the shift `(offset, frac)` back toward zero by `delta`
/// (in 1/`FIXED_ONE` pixels) when the hero moved the way the shift points,
/// stopping at zero. Returns the new `(offset, frac)`.
fn absorb_axis(offset: i32, frac: i32, delta: i64) -> (i32, i32) {
    let total = i64::from(offset)
        .saturating_mul(FIXED_ONE)
        .saturating_add(i64::from(frac));
    if total == 0 || delta == 0 || (total > 0) != (delta > 0) {
        return (offset, frac);
    }
    let left = if total > 0 {
        total.saturating_sub(delta).max(0)
    } else {
        total.saturating_sub(delta).min(0)
    };
    let whole = i32::try_from(left / FIXED_ONE).unwrap_or(0);
    let rest = i32::try_from(left % FIXED_ONE).unwrap_or(0);
    (whole, rest)
}

impl ScreenScroll {
    /// The shift drawn now, in pixels.
    pub fn offset(&self) -> (i32, i32) {
        self.offset
    }

    /// Returns whether the camera is locked (a command placed it and it has not been released).
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// True while a timed scroll runs: command 281 "(Wait)" holds the
    /// event.
    pub fn is_moving(&self) -> bool {
        self.motion.is_some()
    }

    /// Tells the scroll the map, the view and the followed camera it is bounded by.
    pub fn set_space(&mut self, space: ScrollSpace) {
        self.space = space;
    }

    /// Where the scroll ends: its target, or the offset when still.
    fn target(&self) -> (i32, i32) {
        self.motion.map_or(self.offset, |m| self.bounded(m.to))
    }

    /// Op 0: shifts the screen a further `(dx, dy)` pixels at `speed`.
    pub fn scroll_by(&mut self, dx: i32, dy: i32, speed: i32) {
        let (x, y) = self.target();
        self.move_to((x.wrapping_add(dx), y.wrapping_add(dy)), speed);
    }

    /// Op 1: back to the hero (no shift), unlocked. The scroll starts from the view on screen,
    /// so a locked camera covers only what lies between it and the followed one.
    pub fn return_to_hero(&mut self, speed: i32) {
        if self.locked {
            self.offset = self.locked_view_from_followed();
        }
        self.locked = false;
        self.reset_tracking();
        self.move_to((0, 0), speed);
    }

    /// The shift that keeps the locked view where it is once it is measured from the followed
    /// camera, the shorter way round on a looping axis.
    fn locked_view_from_followed(&self) -> (i32, i32) {
        let (space, base, shift) = (&self.space, self.base(), self.bounded(self.offset));
        let axis = |base: i32, shift: i32, followed: i32, map: i32, wraps: bool| {
            let distance = i64::from(base)
                .saturating_add(i64::from(shift))
                .saturating_sub(i64::from(followed));
            let map = i64::from(map);
            let distance = if wraps && map > 0 {
                let half = map / 2;
                distance
                    .saturating_add(half)
                    .rem_euclid(map)
                    .saturating_sub(half)
            } else {
                distance
            };
            i32::try_from(distance).unwrap_or(shift)
        };
        (
            axis(
                base.0,
                shift.0,
                space.followed.0,
                space.map.0,
                space.loops.0,
            ),
            axis(
                base.1,
                shift.1,
                space.followed.1,
                space.map.1,
                space.loops.1,
            ),
        )
    }

    /// Op 2: the camera stops following the hero.
    pub fn lock(&mut self) {
        self.locked = true;
        self.reset_tracking();
    }

    /// Forgets the followed position and the sub-pixel shift.
    fn reset_tracking(&mut self) {
        self.last_followed = None;
        self.frac = (0, 0);
    }

    /// While the camera follows the hero, lets a hero move toward the side the
    /// shift points absorb that shift, so the camera stays still until the
    /// hero reaches the screen center. Called with the same `followed` more
    /// than once in a frame it absorbs only once.
    fn absorb_hero_motion(&mut self, followed: (f32, f32)) {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "a pixel position goes to fixed point; float-to-int saturates"
        )]
        let now = (
            (f64::from(followed.0) * FIXED_ONE as f64).round() as i64,
            (f64::from(followed.1) * FIXED_ONE as f64).round() as i64,
        );
        let last = self.last_followed.replace(now);
        if self.motion.is_some() {
            return;
        }
        let Some(last) = last else { return };
        let dx = now.0.saturating_sub(last.0);
        let dy = now.1.saturating_sub(last.1);
        (self.offset.0, self.frac.0) = absorb_axis(self.offset.0, self.frac.0, dx);
        (self.offset.1, self.frac.1) = absorb_axis(self.offset.1, self.frac.1, dy);
    }

    /// Op 3: the camera follows the hero again.
    pub fn unlock(&mut self) {
        self.locked = false;
    }

    /// The camera corner the offset is added to: where a lock pinned it (the followed one before
    /// the first read), else the hero-following camera.
    fn base(&self) -> (i32, i32) {
        if self.locked {
            self.anchor.unwrap_or(self.space.followed)
        } else {
            self.space.followed
        }
    }

    /// `offset` kept so the camera stays in `[0, map - view]` on every axis that does not wrap
    /// (pinned at 0 when the map is no bigger than the view; a map of unknown size, 0, is not bounded).
    fn bounded(&self, offset: (i32, i32)) -> (i32, i32) {
        let space = &self.space;
        let base = self.base();
        let axis = |value: i32, base: i32, view: i32, map: i32, wraps: bool| {
            if wraps || map <= 0 {
                return value;
            }
            let low = i64::from(base).saturating_neg();
            let high = i64::from(map)
                .saturating_sub(i64::from(view))
                .saturating_sub(i64::from(base))
                .max(low);
            i32::try_from(i64::from(value).clamp(low, high)).unwrap_or(value)
        };
        (
            axis(offset.0, base.0, space.view.0, space.map.0, space.loops.0),
            axis(offset.1, base.1, space.view.1, space.map.1, space.loops.1),
        )
    }

    /// Starts moving the shift to `to`. The view never leaves the map, but a timed scroll still
    /// lasts the whole requested distance: the edge stops the picture, not the wait.
    fn move_to(&mut self, to: (i32, i32), speed: i32) {
        let from = self.bounded(self.offset);
        self.offset = from;
        self.frac = (0, 0);
        let distance = i64::from(to.0.wrapping_sub(from.0).unsigned_abs())
            .max(i64::from(to.1.wrapping_sub(from.1).unsigned_abs()));
        if speed >= SCROLL_INSTANT || distance == 0 {
            self.offset = self.bounded(to);
            self.motion = None;
            return;
        }
        // `2^(speed - 1)` pixels a frame, i.e. `distance × 2 / 2^speed`
        // frames, rounded up.
        let per_frame_halves = 1_i64 << speed.clamp(0, 7);
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`distance` is a widened `u32` below 2^32, and `per_frame_halves` is a power of two in `1..=128`"
        )]
        let frames = (distance * 2 + per_frame_halves - 1) / per_frame_halves;
        self.motion = Some(ScrollMotion {
            from,
            to,
            frames: i32::try_from(frames.max(1)).unwrap_or(i32::MAX),
            done: 0,
        });
    }

    /// Advances one frame.
    pub fn tick(&mut self) {
        let Some(mut motion) = self.motion else {
            return;
        };
        motion.done = motion.done.saturating_add(1);
        if motion.done >= motion.frames {
            self.offset = self.bounded(motion.to);
            self.motion = None;
            return;
        }
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "`i32`s widened to `i64`: `step` is below 2^32 in magnitude, `done` is below `frames` (at most `i32::MAX`, at least 1), so the product stays below 2^63"
        )]
        let at = |from: i32, to: i32| {
            let step = i64::from(to) - i64::from(from);
            i32::try_from(
                i64::from(from) + step * i64::from(motion.done) / i64::from(motion.frames),
            )
            .unwrap_or(to)
        };
        self.offset = self.bounded((
            at(motion.from.0, motion.to.0),
            at(motion.from.1, motion.to.1),
        ));
        self.motion = Some(motion);
    }

    /// Puts the camera at an absolute position on one axis (system variables
    /// 104 / 105). While the screen is locked the position replaces
    /// the pinned one (and the scroll's shift on that axis); otherwise the
    /// hero-following code overwrites it from the next frame
    /// ([`Self::begin_frame`]).
    pub fn place_camera(&mut self, write: CameraWrite) {
        self.reset_tracking();
        match write {
            CameraWrite::X(x) => self.placed[0] = Some(x),
            CameraWrite::Y(y) => self.placed[1] = Some(y),
        }
    }

    /// A transfer put the camera on the hero. Locked or not, the scroll's
    /// shift, its running motion and any placed camera write are dropped, so
    /// a shift from the map left does not leak onto the new one. A locked
    /// screen is also pinned again where `followed` is; an unlocked one
    /// keeps following the hero (no anchor is set).
    pub fn recenter(&mut self, followed: (f32, f32)) {
        if self.locked {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::as_conversions,
                reason = "a float-to-int `as` saturates and maps NaN to 0, which is the intended rounding of the camera"
            )]
            let anchor = (followed.0.round() as i32, followed.1.round() as i32);
            self.anchor = Some(anchor);
        }
        self.offset = (0, 0);
        self.motion = None;
        self.placed = [None; 2];
        self.reset_tracking();
    }

    /// Starts a frame: a camera position written while the hero was being
    /// followed does not outlast the frame. A locked one is kept until the
    /// camera is next asked for.
    pub fn begin_frame(&mut self) {
        if !self.locked {
            self.placed = [None; 2];
        }
    }

    /// Whether a camera write (system variable 104 / 105) waits for the next
    /// [`Self::camera`] on each axis. Such a position is already clamped by
    /// [`CameraSpace`], so it is not clamped again.
    pub fn has_placed(&self) -> (bool, bool) {
        (self.placed[0].is_some(), self.placed[1].is_some())
    }

    /// The camera the scroll gives now, as the runner's camera reads it from
    /// the followed camera of its [`ScrollSpace`]: kept on the map on each
    /// axis that does not wrap, except an axis a camera write placed. For
    /// the commands that run after command 281 in the same frame
    ///; `None` before the
    /// runner told the scroll its space.
    pub fn current_camera(&mut self) -> Option<(i32, i32)> {
        let space = self.space;
        if space == ScrollSpace::default() {
            return None;
        }
        let placed = self.has_placed();
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "a camera corner in pixels rounds to `f32` on purpose, as the runner's camera does"
        )]
        let followed = (space.followed.0 as f32, space.followed.1 as f32);
        let scrolled = self.camera(followed);
        let clamped =
            clamp_scrolled_camera(scrolled, space.view, space.map, space.loops, (0.0, 0.0));
        let x = if placed.0 { scrolled.0 } else { clamped.0 };
        let y = if placed.1 { scrolled.1 } else { clamped.1 };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "a float to int `as` saturates, which is the intended clamp of an absurd camera position"
        )]
        let camera = (x as i32, y as i32);
        Some(camera)
    }

    /// The camera's top-left corner on the map for a hero-following camera
    /// at `followed`: shifted by the offset, or by it from where the lock
    /// pinned the camera; a position the camera variables wrote replaces
    /// it on its axis.
    ///
    /// A write on a locked screen cancels a timed scroll under way (the
    /// other axis keeps the shift it had reached).
    pub fn camera(&mut self, followed: (f32, f32)) -> (f32, f32) {
        #[allow(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "pixel positions go between `i32` and `f32`: float-to-int saturates and int-to-float rounds, both intended for the camera"
        )]
        let (base, (dx, dy)) = {
            let base = if self.locked {
                let anchor = self
                    .anchor
                    .get_or_insert((followed.0.round() as i32, followed.1.round() as i32));
                if let Some(x) = self.placed[0].take() {
                    anchor.0 = x;
                    self.offset.0 = 0;
                    self.motion = None;
                }
                if let Some(y) = self.placed[1].take() {
                    anchor.1 = y;
                    self.offset.1 = 0;
                    self.motion = None;
                }
                (anchor.0 as f32, anchor.1 as f32)
            } else {
                self.anchor = None;
                self.absorb_hero_motion(followed);
                followed
            };
            let frac = |f: i32| f as f32 / FIXED_ONE as f32;
            (
                base,
                (
                    self.offset.0 as f32 + frac(self.frac.0),
                    self.offset.1 as f32 + frac(self.frac.1),
                ),
            )
        };
        let mut camera = (base.0 + dx, base.1 + dy);
        if !self.locked {
            #[allow(
                clippy::cast_precision_loss,
                clippy::as_conversions,
                reason = "a pixel position rounds to `f32` on purpose"
            )]
            {
                camera.0 = self.placed[0].map_or(camera.0, |x| x as f32);
                camera.1 = self.placed[1].map_or(camera.1, |y| y as f32);
            }
        }
        camera
    }
}

/// A write to system variable 104 (camera X) or 105 (camera Y), already
/// clamped by [`CameraSpace`], in pixels from the map's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraWrite {
    /// The camera's X in pixels.
    X(i32),
    /// The camera's Y in pixels.
    Y(i32),
}

/// What system variables 104 / 105 clamp and wrap their values by (The UTF-8 3.x game getter, setter): the map and the screen
/// in pixels, and the tile size. Everything 0 until the runner knows the
/// map, which leaves a position as it is and a write at 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CameraSpace {
    /// The map's size, `(W * ts, H * ts)`.
    pub map: (i32, i32),
    /// The screen's size in pixels.
    pub screen: (i32, i32),
    /// The tile size `ts`.
    pub tile: i32,
}

impl CameraSpace {
    /// A write to X: kept in `[0, map - screen]`, 0 when the map is
    /// narrower than the screen.
    pub fn clamp_x(&self, value: i32) -> i32 {
        Self::clamp(value, self.map.0, self.screen.0, 0)
    }

    /// A write to Y: as X, but the limit is one more (`map - screen + 1`).
    pub fn clamp_y(&self, value: i32) -> i32 {
        Self::clamp(value, self.map.1, self.screen.1, 1)
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "three `i32`s widened to `i64` cannot overflow a sum"
    )]
    fn clamp(value: i32, map: i32, screen: i32, extra: i32) -> i32 {
        let high = i64::from(map) - i64::from(screen) + i64::from(extra);
        let clamped = i64::from(value).max(0).min(high).max(0);
        i32::try_from(clamped).unwrap_or(0)
    }

    /// What variable 104 reads for the camera at `x`: modulo the map's
    /// width, less the width while above `(W - 10) * ts`.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`10 * tile` is an `i32` widened to `i64` times 10, which cannot overflow"
    )]
    pub fn wrap_x(&self, x: i32) -> i32 {
        Self::wrap(
            x,
            self.map.0,
            i64::from(self.map.0) - 10 * i64::from(self.tile),
        )
    }

    /// What variable 105 reads for the camera at `y`: modulo the map's
    /// height, less the height while above `(H - 1) * ts`.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "the difference of two `i32`s widened to `i64` cannot overflow"
    )]
    pub fn wrap_y(&self, y: i32) -> i32 {
        Self::wrap(y, self.map.1, i64::from(self.map.1) - i64::from(self.tile))
    }

    #[allow(
        clippy::arithmetic_side_effects,
        reason = "`span` is a positive `i32` widened to `i64` (checked above) and `edge` is built from `i32`s, so every operand is below 2^37"
    )]
    fn wrap(position: i32, span: i32, edge: i64) -> i32 {
        if span <= 0 {
            return position;
        }
        let span = i64::from(span);
        let mut value = i64::from(position) % span;
        if value > edge {
            value -= (value - edge + span - 1) / span * span;
        }
        i32::try_from(value).unwrap_or(position)
    }
}

/// The top-left corner of a `screen`-sized view centered on `target` (pixels
/// on the map), kept inside a map of `map` pixels, or pinned to the top-left (0) on an axis
/// where the map is no bigger than the screen. An axis on which the map wraps (`loops`, the map's
/// "loop" setting) has no edge: the view is centered on `target` whatever the map's size.
pub fn follow_camera(
    target: (f32, f32),
    screen: (i32, i32),
    map: (i32, i32),
    loops: (bool, bool),
) -> (f32, f32) {
    #[allow(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "pixel sizes round to `f32` on purpose, as the camera math is single precision"
    )]
    let axis = |target: f32, screen: i32, map: i32, wraps: bool| {
        let (screen, map) = (screen as f32, map as f32);
        if wraps {
            target - screen / 2.0
        } else if map <= screen {
            0.0
        } else {
            (target - screen / 2.0).clamp(0.0, map - screen)
        }
    };
    (
        axis(target.0, screen.0, map.0, loops.0),
        axis(target.1, screen.1, map.1, loops.1),
    )
}

/// [`follow_camera`] under a map zoom of `percent` around `center` (screen pixels). A zoom above
/// 100 % shows only the part of the screen the zoom keeps, `[c - c / z, c + (screen - c) / z]`
/// around the center `c` at zoom `z`, so that part, not the whole screen, is what stays on the
/// map: a map as big as the screen can still be followed by the hero while it is zoomed in, and
/// the zoom lands on the hero's surroundings instead of the screen's middle. A map smaller than
/// that part is centered in it. Inferred from a game whose title zooms its screen-sized map to
/// 300 %, whose native frame shows the clearing around the hero; not confirmed in `Game.exe`. At 100 %
/// or less it is [`follow_camera`].
///
/// An axis on which the map wraps (`loops`) is never clamped, zoomed or not: the view is centered
/// on `target` (`target - screen / 2`), as Game.exe's camera centering and hero follow skip the
/// map-edge clamp on a looping axis.
pub fn follow_camera_zoomed(
    target: (f32, f32),
    screen: (i32, i32),
    map: (i32, i32),
    center: (i32, i32),
    percent: i32,
    loops: (bool, bool),
) -> (f32, f32) {
    if percent <= 100 {
        return follow_camera(target, screen, map, loops);
    }
    #[allow(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "pixel sizes round to `f32` on purpose, as the camera math is single precision"
    )]
    let axis = |target: f32, screen: i32, map: i32, center: i32, wraps: bool| {
        let (screen, map, center) = (screen as f32, map as f32, center as f32);
        if wraps {
            return target - screen / 2.0;
        }
        let zoom = percent as f32 / 100.0;
        let low = -(center - center / zoom);
        let high = map - center - (screen - center) / zoom;
        let camera = if high < low {
            if map <= screen {
                0.0
            } else {
                (low + high) / 2.0
            }
        } else {
            (target - screen / 2.0).clamp(low, high)
        };
        // A map bigger than the screen never scrolls past its own bounds, zoomed or not, so
        // `link_to_scroll` pictures stay aligned with the map.
        if map > screen {
            camera.clamp(0.0, map - screen)
        } else {
            camera
        }
    };
    (
        axis(target.0, screen.0, map.0, center.0, loops.0),
        axis(target.1, screen.1, map.1, center.1, loops.1),
    )
}

/// Keeps a camera moved by command 281 on the map: each axis that does not wrap (`loops`) is
/// clamped to `[margin, map - view + margin]`, where `margin` is how far the nominal view sits
/// inside a widened one (0 without "Extend Map"); a map no bigger than the view pins it at
/// `margin`. A wrapping axis, or a map of unknown size (0), is left as it is.
pub fn clamp_scrolled_camera(
    camera: (f32, f32),
    view: (i32, i32),
    map: (i32, i32),
    loops: (bool, bool),
    margin: (f32, f32),
) -> (f32, f32) {
    #[allow(
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "pixel sizes round to `f32` on purpose, as the camera math is single precision"
    )]
    let axis = |value: f32, view: i32, map: i32, wraps: bool, margin: f32| {
        if wraps || map <= 0 {
            return value;
        }
        let low = margin;
        let high = (map as f32 - view as f32 + margin).max(low);
        value.clamp(low, high)
    };
    (
        axis(camera.0, view.0, map.0, loops.0, margin.0),
        axis(camera.1, view.1, map.1, loops.1, margin.1),
    )
}

/// `to - (to - from) × remaining / total`, truncated; `to` when `total` is 0.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`i32`s widened to `i64`: the difference is below 2^32 and `remaining` below 2^31, so the product and the final difference stay below 2^63; a zero `total` returns first"
)]
fn eased(to: i32, from: i32, remaining: i32, total: i32) -> i32 {
    if total == 0 {
        return to;
    }
    let value =
        i64::from(to) - (i64::from(to) - i64::from(from)) * i64::from(remaining) / i64::from(total);
    i32::try_from(value).unwrap_or(to)
}

/// The offset command 151 stores for percentage `percent`:
/// `(percent - 100) × 255 / 100`, truncated toward 0, kept in 16 bits.
pub fn tone_offset(percent: i32) -> i16 {
    low16(percent.wrapping_sub(100).wrapping_mul(255) / 100)
}

/// The low 16 bits of `value`, as Game.exe's 16-bit stores keep them.
fn low16(value: i32) -> i16 {
    let [low, high, ..] = value.to_le_bytes();
    i16::from_le_bytes([low, high])
}

crate::savestate::codec::persist_struct!(ScreenTone {
    current,
    target,
    start,
    remaining,
    total,
    flash_color,
    flash_remaining,
    flash_total
});
crate::savestate::codec::persist_struct!(MapZoom {
    current,
    from,
    to,
    remaining,
    total
});
crate::savestate::codec::persist_struct!(ShakeAxis {
    amplitude,
    speed,
    remaining,
    offset,
    direction
});
crate::savestate::codec::persist_struct!(ScreenShake {
    horizontal,
    vertical
});
crate::savestate::codec::persist_struct!(ScrollMotion {
    from,
    to,
    frames,
    done
});
crate::savestate::codec::persist_struct!(ScreenScroll {
    offset,
    space,
    locked,
    anchor,
    motion,
    placed
} skip { last_followed, frac });

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn scroll_stays_at_zero_when_a_non_wrapping_map_fits_the_view() {
        // Windows-confirmed 2026-12-18; confirmed on v3.691 only, other eras unverified.
        for map in [(320, 240), (160, 160)] {
            let mut scroll = ScreenScroll::default();
            scroll.set_space(ScrollSpace {
                view: (320, 240),
                map,
                loops: (false, false),
                followed: (0, 0),
            });
            scroll.scroll_by(32, 16, 0);
            for _ in 0..8 {
                scroll.tick();
            }
            assert_eq!(scroll.offset(), (0, 0), "timed scroll leaked on {map:?}");
            scroll.scroll_by(32, 16, SCROLL_INSTANT);
            assert_eq!(scroll.offset(), (0, 0), "instant scroll leaked on {map:?}");
            assert_eq!(
                clamp_scrolled_camera((12.0, 8.0), (320, 240), map, (false, false), (0.0, 0.0)),
                (0.0, 0.0),
                "{map:?}"
            );
        }
    }

    fn shifted_up() -> ScreenScroll {
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(0, -14, 8);
        scroll.tick();
        scroll
    }

    #[test]
    fn hero_moving_toward_the_shift_leaves_the_camera_still() {
        let mut scroll = shifted_up();
        assert_eq!(scroll.camera((100.0, 200.0)), (100.0, 186.0));
        // Up 3: the shift shrinks to -11, the camera stays at 186.
        assert_eq!(scroll.camera((100.0, 197.0)), (100.0, 186.0));
        assert_eq!(scroll.camera((100.0, 197.0)), (100.0, 186.0));
        // Past the center the rest is clamped at 0 and the camera follows.
        assert_eq!(scroll.camera((100.0, 180.0)), (100.0, 180.0));
        assert_eq!(scroll.offset(), (0, 0));
    }

    #[test]
    fn hero_moving_away_scrolls_the_camera_normally() {
        let mut scroll = shifted_up();
        scroll.camera((100.0, 200.0));
        assert_eq!(scroll.camera((100.0, 210.0)), (100.0, 196.0));
        assert_eq!(scroll.offset(), (0, -14));
    }

    #[test]
    fn fractional_hero_steps_keep_the_camera_stationary() {
        let mut scroll = shifted_up();
        scroll.camera((100.0, 200.0));
        for step in 1_u8..=4 {
            let y = 200.0 - 2.5 * f32::from(step);
            assert_eq!(scroll.camera((100.0, y)), (100.0, 186.0));
        }
    }

    #[test]
    fn resets_drop_the_tracked_hero_position() {
        let mut scroll = shifted_up();
        scroll.camera((100.0, 200.0));
        scroll.recenter((100.0, 50.0));
        assert_eq!(scroll.camera((100.0, 50.0)), (100.0, 50.0));
        scroll.scroll_by(0, -14, 8);
        scroll.tick();
        scroll.lock();
        assert_eq!(scroll.camera((100.0, 60.0)), (100.0, 46.0));
        assert_eq!(scroll.camera((100.0, 40.0)), (100.0, 46.0));
    }

    /// A map that wraps on neither axis.
    const NO_LOOP: (bool, bool) = (false, false);

    fn scrolled(frames: usize, scroll: &mut ScreenScroll) -> Vec<(i32, i32)> {
        (0..frames)
            .map(|_| {
                scroll.tick();
                scroll.offset()
            })
            .collect()
    }

    /// A 3600x1200 map under a 1280x960 view, the camera following a hero at y = 240.
    fn wide_map_space() -> ScrollSpace {
        ScrollSpace {
            view: (1280, 960),
            map: (3600, 1200),
            loops: (false, false),
            followed: (1000, 240),
        }
    }

    #[test]
    fn a_scroll_past_the_map_edge_stops_at_the_edge() {
        let mut scroll = ScreenScroll::default();
        scroll.set_space(wide_map_space());
        scroll.scroll_by(0, -800, SCROLL_INSTANT);
        // Valid offsets on Y are [-240, 0]: the camera sits at 240 and the map has 240 spare.
        assert_eq!(scroll.offset(), (0, -240));
        scroll.scroll_by(0, 5000, SCROLL_INSTANT);
        assert_eq!(scroll.offset(), (0, 0));
    }

    #[test]
    fn a_timed_scroll_past_the_edge_returns_without_the_lost_frames() {
        let mut scroll = ScreenScroll::default();
        scroll.set_space(wide_map_space());
        scroll.scroll_by(0, -800, 7);
        // The picture stops at -240 after 4 frames, but the 800 px requested still take 13.
        assert_eq!(scrolled(4, &mut scroll).last(), Some(&(0, -240)));
        assert!(scroll.is_moving());
        assert_eq!(scrolled(9, &mut scroll).last(), Some(&(0, -240)));
        assert!(!scroll.is_moving());
        scroll.return_to_hero(7);
        assert_eq!(scrolled(4, &mut scroll).last(), Some(&(0, 0)));
        assert!(!scroll.is_moving());
    }

    #[test]
    fn a_timed_scroll_stopped_by_the_edge_lasts_its_requested_distance() {
        // A 1240x880 map under a 960x720 view, the camera 160 px from the top.
        let space = ScrollSpace {
            view: (960, 720),
            map: (1240, 880),
            loops: (false, false),
            followed: (20, 160),
        };
        let mut scroll = ScreenScroll::default();
        scroll.set_space(space);
        // Speed 1 is 1 px a frame: 200 px take 200 frames, the picture stops after 160.
        scroll.scroll_by(0, -200, 1);
        let seen = scrolled(199, &mut scroll);
        assert_eq!(seen[158], (0, -159));
        assert_eq!(seen[159], (0, -160));
        assert_eq!(seen[198], (0, -160));
        assert!(scroll.is_moving());
        scroll.tick();
        assert!(!scroll.is_moving());
        assert_eq!(scroll.offset(), (0, -160));
        // A scroll the edge does not stop is unchanged.
        let mut free = ScreenScroll::default();
        free.set_space(ScrollSpace {
            map: (1200, 1200),
            followed: (20, 480),
            ..space
        });
        free.scroll_by(0, -320, 1);
        assert_eq!(scrolled(319, &mut free).last(), Some(&(0, -319)));
        assert!(free.is_moving());
        free.tick();
        assert!(!free.is_moving());
    }

    #[test]
    fn a_scroll_chained_to_a_stopped_one_starts_from_the_edge() {
        let mut scroll = ScreenScroll::default();
        scroll.set_space(wide_map_space());
        scroll.scroll_by(0, -800, 7);
        scroll.scroll_by(0, 100, SCROLL_INSTANT);
        assert_eq!(scroll.offset(), (0, -140));
    }

    #[test]
    fn a_locked_scroll_is_bounded_from_where_the_lock_pinned_the_camera() {
        let mut scroll = ScreenScroll::default();
        scroll.set_space(wide_map_space());
        scroll.lock();
        scroll.camera((1000.0, 240.0));
        scroll.set_space(ScrollSpace {
            followed: (2000, 600),
            ..wide_map_space()
        });
        scroll.scroll_by(-5000, 5000, SCROLL_INSTANT);
        // The anchor (1000, 240) bounds the shift, not the hero-following camera.
        assert_eq!(scroll.offset(), (-1000, 0));
        scroll.scroll_by(9000, 0, SCROLL_INSTANT);
        assert_eq!(scroll.offset(), (3600 - 1280 - 1000, 0));
    }

    /// A 3200x3240 map in a 1280x960 view, the hero camera at `(500, y)`.
    fn tall_map_space(y: i32) -> ScrollSpace {
        ScrollSpace {
            map: (3200, 3240),
            view: (1280, 960),
            loops: (false, false),
            followed: (500, y),
        }
    }

    /// Locks the camera at y 1980, shifts it `shift` pixels, puts the hero camera at
    /// `followed` and returns at 2 pixels a frame: the view's y each frame until it stops.
    fn locked_return(shift: i32, followed: i32) -> Vec<f32> {
        let mut scroll = ScreenScroll::default();
        scroll.set_space(tall_map_space(1980));
        scroll.lock();
        scroll.camera((500.0, 1980.0));
        scroll.scroll_by(0, shift, SCROLL_INSTANT);
        scroll.set_space(tall_map_space(followed));
        let view = |scroll: &mut ScreenScroll| scroll.camera((500.0, followed as f32)).1;
        let mut views = vec![view(&mut scroll)];
        scroll.return_to_hero(2);
        views.push(view(&mut scroll));
        while scroll.is_moving() {
            scroll.tick();
            views.push(view(&mut scroll));
        }
        views
    }

    #[test]
    fn a_return_after_a_lock_covers_what_lies_between_the_view_and_the_hero() {
        // The hero walked toward the shifted view (1380), or away from it.
        for (followed, frames) in [(1700, 160), (2100, 360)] {
            let views = locked_return(-600, followed);
            assert_eq!(views[0], 1380.0, "the locked view");
            assert_eq!(views[1], 1380.0, "unlocking moves nothing");
            assert_eq!(views.len(), frames + 2, "hero camera at {followed}");
            assert_eq!(views.last(), Some(&(followed as f32)));
        }
    }

    #[test]
    fn a_return_from_a_lock_at_the_map_edge_starts_at_the_edge() {
        // A shift past the top of the map stops at 0, and the return starts there.
        let views = locked_return(-5000, 1700);
        assert_eq!((views[1], views.len()), (0.0, 850 + 2));
    }

    #[test]
    fn a_return_after_a_lock_takes_the_short_way_on_a_looping_axis() {
        let looping = |x: i32| ScrollSpace {
            map: (3200, 3240),
            view: (1280, 960),
            loops: (true, false),
            followed: (x, 0),
        };
        let mut scroll = ScreenScroll::default();
        scroll.set_space(looping(3100));
        scroll.lock();
        scroll.camera((3100.0, 0.0));
        scroll.set_space(looping(60));
        scroll.return_to_hero(2);
        // The hero camera is 160 px ahead across the map's edge.
        assert_eq!(scroll.offset(), (-160, 0));
    }

    #[test]
    fn a_wrapping_axis_is_not_bounded_and_a_map_within_the_view_pins_the_camera() {
        let mut scroll = ScreenScroll::default();
        scroll.set_space(ScrollSpace {
            loops: (true, false),
            map: (3600, 900),
            ..wide_map_space()
        });
        scroll.scroll_by(-9000, -9000, SCROLL_INSTANT);
        // X wraps; Y's map (900) is within the view (960), so the camera stays at 0: the offset
        // cancels the followed corner (240).
        assert_eq!(scroll.offset(), (-9000, -240));
    }

    #[test]
    fn a_scroll_without_a_known_map_is_not_bounded() {
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(-800, 800, SCROLL_INSTANT);
        assert_eq!(scroll.offset(), (-800, 800));
    }

    #[test]
    fn a_tone_round_trips_through_its_raw_bytes() {
        let mut tone = ScreenTone::default();
        tone.change([50, 50, 80], 9);
        tone.tick();
        tone.flash([100, 0, 50], 4);
        let raw = tone.to_raw();
        assert_eq!(ScreenTone::from_raw(&raw), Some(tone));
        assert_eq!(ScreenTone::from_raw(&raw[..31]), None);
        // Red 50 % is offset -127, little-endian.
        let mut shown = ScreenTone::default();
        shown.change([50, 50, 80], 0);
        shown.tick();
        shown.tick();
        assert_eq!(shown.to_raw()[..6], [0x81, 0xFF, 0x81, 0xFF, 0xCD, 0xFF]);
    }

    #[test]
    fn a_recentred_locked_camera_is_pinned_where_the_hero_is_with_no_shift() {
        let mut scroll = ScreenScroll::default();
        scroll.lock();
        scroll.scroll_by(16, 8, SCROLL_INSTANT);
        assert_eq!(scroll.camera((100.0, 100.0)), (116.0, 108.0));
        scroll.recenter((144.0, 40.0));
        assert_eq!(scroll.camera((300.0, 300.0)), (144.0, 40.0));
        assert!(scroll.is_locked(), "the lock goes on");
    }

    #[test]
    fn recentring_an_unlocked_camera_clears_shift_motion_and_placement() {
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(16, 8, SCROLL_INSTANT);
        scroll.scroll_by(32, 32, 10);
        scroll.place_camera(CameraWrite::X(50));
        scroll.place_camera(CameraWrite::Y(60));
        scroll.recenter((144.0, 40.0));
        assert_eq!(scroll.offset(), (0, 0));
        assert!(scroll.motion.is_none());
        assert_eq!(scroll.placed, [None; 2]);
        assert!(!scroll.is_locked());
        assert_eq!(scroll.anchor, None, "no pin without a lock");
        assert_eq!(scroll.camera((100.0, 100.0)), (100.0, 100.0));
    }

    #[test]
    fn recentring_a_locked_camera_keeps_the_lock_and_moves_the_anchor() {
        let mut scroll = ScreenScroll::default();
        scroll.lock();
        scroll.scroll_by(32, 32, 10);
        scroll.place_camera(CameraWrite::X(50));
        scroll.recenter((144.4, 40.6));
        assert!(scroll.is_locked());
        assert_eq!(scroll.anchor, Some((144, 41)));
        assert_eq!(scroll.offset(), (0, 0));
        assert!(scroll.motion.is_none());
        assert_eq!(scroll.placed, [None; 2]);
    }

    #[test]
    fn a_placed_camera_lasts_a_frame_while_following_the_hero() {
        let mut scroll = ScreenScroll::default();
        scroll.place_camera(CameraWrite::X(50));
        assert_eq!(scroll.camera((168.0, 128.0)), (50.0, 128.0));
        assert_eq!(scroll.camera((170.0, 128.0)), (50.0, 128.0), "same frame");
        scroll.begin_frame();
        assert_eq!(scroll.camera((170.0, 128.0)), (170.0, 128.0));
    }

    #[test]
    fn a_placed_camera_stays_while_the_screen_is_locked() {
        let mut scroll = ScreenScroll::default();
        scroll.lock();
        scroll.place_camera(CameraWrite::X(50));
        scroll.place_camera(CameraWrite::Y(30));
        assert_eq!(scroll.camera((168.0, 128.0)), (50.0, 30.0));
        scroll.begin_frame();
        assert_eq!(scroll.camera((400.0, 200.0)), (50.0, 30.0), "pinned");
        // A write on one axis leaves the other where it was.
        scroll.place_camera(CameraWrite::X(49));
        assert_eq!(scroll.camera((400.0, 200.0)), (49.0, 30.0));
        // A lock written before the first look still pins the hero's axis.
        let mut late = ScreenScroll::default();
        late.lock();
        late.place_camera(CameraWrite::X(7));
        late.begin_frame();
        assert_eq!(late.camera((168.0, 128.0)), (7.0, 128.0));
    }

    #[test]
    fn a_placed_camera_replaces_the_scroll_offset_on_a_locked_axis() {
        let mut scroll = ScreenScroll::default();
        scroll.lock();
        scroll.scroll_by(16, 8, SCROLL_INSTANT);
        assert_eq!(scroll.camera((100.0, 100.0)), (116.0, 108.0));
        scroll.place_camera(CameraWrite::X(40));
        assert_eq!(scroll.camera((100.0, 100.0)), (40.0, 108.0));
        assert_eq!(scroll.offset(), (0, 8));
    }

    #[test]
    fn the_hero_takes_the_camera_back_after_an_unlock_or_a_return() {
        for release in [ScreenScroll::unlock, |s: &mut ScreenScroll| {
            s.return_to_hero(SCROLL_INSTANT);
        }] {
            let mut scroll = ScreenScroll::default();
            scroll.lock();
            scroll.place_camera(CameraWrite::X(50));
            assert_eq!(scroll.camera((168.0, 128.0)), (50.0, 128.0));
            release(&mut scroll);
            scroll.begin_frame();
            assert_eq!(scroll.camera((200.0, 128.0)), (200.0, 128.0));
        }
    }

    #[test]
    fn camera_space_clamps_and_wraps_per_axis() {
        let space = CameraSpace {
            map: (640, 480),
            screen: (320, 240),
            tile: 16,
        };
        assert_eq!((space.clamp_x(400), space.clamp_y(400)), (320, 241));
        assert_eq!((space.clamp_x(-3), space.clamp_y(-3)), (0, 0));
        assert_eq!((space.wrap_x(600), space.wrap_y(479)), (-40, -1));
        let narrow = CameraSpace {
            map: (100, 100),
            screen: (320, 240),
            tile: 16,
        };
        assert_eq!((narrow.clamp_x(5), narrow.clamp_y(5)), (0, 0));
        assert_eq!(CameraSpace::default().wrap_x(9), 9);
    }

    #[test]
    fn instant_scrolls_add_at_once() {
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(32, -16, SCROLL_INSTANT);
        assert_eq!((scroll.offset(), scroll.is_moving()), ((32, -16), false));
        // Zero distance is instant at any speed.
        scroll.scroll_by(0, 0, 1);
        assert!(!scroll.is_moving());
        // They add up.
        scroll.scroll_by(-2, 6, SCROLL_INSTANT);
        assert_eq!(scroll.offset(), (30, -10));
    }

    #[test]
    fn timed_scrolls_move_by_two_to_the_speed_less_one_pixels_a_frame() {
        // Speed 2: 2 px a frame, so 6 px take 3 frames.
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(0, 6, 2);
        assert!(scroll.is_moving());
        assert_eq!(scrolled(3, &mut scroll), [(0, 2), (0, 4), (0, 6)]);
        assert!(!scroll.is_moving());
        // Speed 0: half a pixel a frame, 2 frames a pixel.
        let mut slow = ScreenScroll::default();
        slow.scroll_by(-3, 1, 0);
        let path = scrolled(6, &mut slow);
        assert_eq!(path.last(), Some(&(-3, 1)));
        assert!(!slow.is_moving());
        assert_eq!(path[1], (-1, 0), "the longer axis sets the pace");
        // The distance is that of the longer axis; even a pixel takes a frame.
        let mut one = ScreenScroll::default();
        one.scroll_by(1, 0, 7);
        assert!(one.is_moving());
        assert_eq!(scrolled(1, &mut one), [(1, 0)]);
    }

    #[test]
    fn a_scroll_started_midway_adds_to_the_target() {
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(0, 8, 1);
        scrolled(2, &mut scroll);
        scroll.scroll_by(0, 4, SCROLL_INSTANT);
        assert_eq!(scroll.offset(), (0, 12), "an instant add settles the move");
        assert!(!scroll.is_moving());
    }

    #[test]
    fn returning_to_the_hero_unlocks_and_eases_back() {
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(0, -8, SCROLL_INSTANT);
        scroll.lock();
        assert!(scroll.is_locked());
        scroll.return_to_hero(2);
        assert!(!scroll.is_locked());
        assert_eq!(
            scrolled(4, &mut scroll),
            [(0, -6), (0, -4), (0, -2), (0, 0)]
        );
        scroll.scroll_by(5, 5, SCROLL_INSTANT);
        scroll.return_to_hero(SCROLL_INSTANT);
        assert_eq!(scroll.offset(), (0, 0));
    }

    #[test]
    fn a_lock_pins_the_camera_where_it_was() {
        let mut scroll = ScreenScroll::default();
        scroll.scroll_by(10, 0, SCROLL_INSTANT);
        assert_eq!(scroll.camera((100.0, 50.0)), (110.0, 50.0));
        scroll.lock();
        assert_eq!(scroll.camera((100.0, 50.0)), (110.0, 50.0));
        // The hero walks on: the camera stays.
        assert_eq!(scroll.camera((140.0, 70.0)), (110.0, 50.0));
        scroll.scroll_by(0, 4, SCROLL_INSTANT);
        assert_eq!(scroll.camera((140.0, 70.0)), (110.0, 54.0));
        scroll.unlock();
        assert_eq!(scroll.camera((140.0, 70.0)), (150.0, 74.0));
    }

    #[test]
    fn the_followed_camera_pins_small_maps_top_left_and_clamps_big_ones() {
        // A 640 x 480 map under a 320 x 240 screen.
        assert_eq!(
            follow_camera((100.0, 100.0), (320, 240), (640, 480), NO_LOOP),
            (0.0, 0.0)
        );
        assert_eq!(
            follow_camera((320.0, 240.0), (320, 240), (640, 480), NO_LOOP),
            (160.0, 120.0)
        );
        assert_eq!(
            follow_camera((600.0, 470.0), (320, 240), (640, 480), NO_LOOP),
            (320.0, 240.0)
        );
        // A map smaller than the screen sits in its top-left corner.
        assert_eq!(
            follow_camera((50.0, 50.0), (320, 240), (200, 100), NO_LOOP),
            (0.0, 0.0)
        );
        // A narrow tall map on a wide screen: only the short axis is pinned.
        assert_eq!(
            follow_camera((128.0, 900.0), (1280, 720), (256, 1280), NO_LOOP),
            (0.0, 540.0)
        );
    }

    #[test]
    fn a_zoomed_in_screen_sized_map_is_followed_around_the_hero() {
        // 300 % around the screen's middle on a map as big as the screen: the part kept is the
        // middle third, so the camera follows the hero (216, 152) unclamped.
        assert_eq!(
            follow_camera_zoomed(
                (216.0, 152.0),
                (1280, 720),
                (1280, 720),
                (640, 360),
                300,
                NO_LOOP
            ),
            (-424.0, -208.0)
        );
        // A hero near the corner stops where the kept part meets the map's edge.
        let (x, y) = follow_camera_zoomed(
            (0.0, 0.0),
            (1280, 720),
            (1280, 720),
            (640, 360),
            300,
            NO_LOOP,
        );
        assert!((x + 426.666_66).abs() < 0.01 && (y + 240.0).abs() < 0.01);
    }

    #[test]
    fn a_zoomed_camera_stays_within_a_map_bigger_than_the_screen() {
        // 300 % on a 1200 px tall map with a 720 px screen: the hero at the bottom would put the
        // zoomed camera past `map - screen` (480); it stops there instead.
        let (_, y) = follow_camera_zoomed(
            (0.0, 1200.0),
            (1280, 720),
            (1280, 1200),
            (640, 360),
            300,
            NO_LOOP,
        );
        assert_eq!(y, 480.0);
        let (_, y) = follow_camera_zoomed(
            (0.0, 0.0),
            (1280, 720),
            (1280, 1200),
            (640, 360),
            300,
            NO_LOOP,
        );
        assert_eq!(y, 0.0);
    }

    #[test]
    fn the_zoomed_camera_is_the_plain_one_at_actual_size_and_zoomed_out() {
        for percent in [100, 50, 1] {
            assert_eq!(
                follow_camera_zoomed(
                    (100.0, 100.0),
                    (320, 240),
                    (640, 480),
                    (160, 120),
                    percent,
                    NO_LOOP
                ),
                follow_camera((100.0, 100.0), (320, 240), (640, 480), NO_LOOP),
            );
        }
    }

    #[test]
    fn a_map_smaller_than_the_screen_stays_top_left_when_zoomed() {
        // 200 % around (160, 120) keeps x 80..240: a 100 px map is narrower than that part and
        // than the screen, so it stays pinned to the top-left.
        let (x, _) = follow_camera_zoomed(
            (50.0, 50.0),
            (320, 240),
            (100, 100),
            (160, 120),
            200,
            NO_LOOP,
        );
        assert_eq!(x, 0.0);
    }

    #[test]
    fn a_looping_axis_is_centered_on_the_target_unclamped() {
        // An 84 x 56 map of 16 px tiles (1344 x 896) on a 1280 x 720 screen at 300 %: the hero
        // near the top-left corner. A looping axis follows the hero past the map's edge; the
        // other keeps its `[0, map - screen]` clamp.
        let (screen, map, center) = ((1280, 720), (1344, 896), (640, 360));
        let hero = (8.0, 8.0);
        assert_eq!(
            follow_camera_zoomed(hero, screen, map, center, 300, (true, true)),
            (-632.0, -352.0)
        );
        assert_eq!(
            follow_camera_zoomed(hero, screen, map, center, 300, (true, false)),
            (-632.0, 0.0)
        );
        assert_eq!(
            follow_camera_zoomed(hero, screen, map, center, 300, (false, true)),
            (0.0, -352.0)
        );
        // Past the far corner too.
        let far = (1340.0, 890.0);
        assert_eq!(
            follow_camera_zoomed(far, screen, map, center, 300, (true, true)),
            (700.0, 530.0)
        );
        assert_eq!(
            follow_camera_zoomed(far, screen, map, center, 300, NO_LOOP),
            (64.0, 176.0)
        );
    }

    #[test]
    fn a_looping_axis_is_centered_at_actual_size_whatever_the_maps_size() {
        // Unzoomed: a map bigger than the screen and one smaller, both looping.
        assert_eq!(
            follow_camera((10.0, 470.0), (320, 240), (640, 480), (true, true)),
            (-150.0, 350.0)
        );
        assert_eq!(
            follow_camera((50.0, 50.0), (320, 240), (200, 100), (true, true)),
            (-110.0, -70.0)
        );
        // A looping x with a clamped y.
        assert_eq!(
            follow_camera((10.0, 470.0), (320, 240), (640, 480), (true, false)),
            (-150.0, 240.0)
        );
    }

    #[test]
    fn tone_and_flash_count_down_by_the_frame_step() {
        // the frames left drop by the frame step,
        // 2 at 30 frames a second.
        let run = |step: u32, ticks: usize| {
            let mut tone = ScreenTone::default();
            tone.change([200, 100, 100], 3);
            tone.flash([100, 100, 100], 5);
            for _ in 0..ticks {
                tone.tick_by(step);
            }
            tone
        };
        // Four frames of change and six of flash: five and six ticks at a
        // step of 1, three at a step of 2.
        let (slow, fast) = (run(1, 3), run(2, 3));
        assert_eq!(fast.offsets(), [255, 0, 0], "arrived");
        assert_ne!(slow.offsets(), [255, 0, 0]);
        assert_eq!(fast.flash_overlay(), None, "flash over");
        assert!(slow.flash_overlay().is_some());
        assert_eq!(run(1, 5).offsets(), [255, 0, 0]);
        assert_eq!(run(1, 6).flash_overlay(), None);
        // The change's easing is the same, only counted faster.
        assert_eq!(run(2, 2).offsets(), run(1, 3).offsets());
        // A step past the frames left stops at the target, not past it.
        assert_eq!(run(60, 2).offsets(), [255, 0, 0]);
        assert_eq!(run(1, 1), {
            let mut once = run(0, 0);
            once.tick();
            once
        });
    }

    #[test]
    fn zoom_words_follow_the_map_record_layout_and_round_trip() {
        // `[to_x, from_x, to_y, from_y, to_zoom, from_zoom, total, remaining, x, y, zoom]`.
        assert_eq!(
            MapZoom::default().to_raw_words(),
            [0, 0, 0, 0, 100, 100, 0, 0, 0, 0, 100]
        );
        assert_eq!(
            MapZoom::from_raw_words([0, 0, 0, 0, 100, 100, 0, 0, 0, 0, 100]),
            MapZoom::default()
        );
        let mut zoom = MapZoom::default();
        zoom.change(160, 120, 200, 10);
        zoom.tick();
        assert_eq!(
            zoom.to_raw_words(),
            [160, 160, 120, 120, 200, 100, 10, 9, 160, 120, 110]
        );
        assert_eq!(MapZoom::from_raw_words(zoom.to_raw_words()), zoom);
        // A restored change goes on from where it stood.
        let mut restored = MapZoom::from_raw_words(zoom.to_raw_words());
        zoom.tick();
        restored.tick();
        assert_eq!(restored, zoom);
    }

    #[test]
    fn zoom_eases_from_the_value_shown() {
        // `TitleMap` event 0 line 60: 200 % around (160, 120) over 10 frames.
        let mut zoom = MapZoom::default();
        zoom.change(160, 120, 200, 10);
        assert!(zoom.is_neutral(), "nothing changes before the first frame");
        zoom.tick();
        // At 100 % the center is not eased: it starts at (160, 120).
        assert_eq!((zoom.center(), zoom.percent()), ((160, 120), 110));
        for _ in 0..8 {
            zoom.tick();
        }
        assert_eq!(zoom.percent(), 190);
        zoom.tick();
        assert_eq!(zoom.percent(), 200);
        zoom.tick();
        assert_eq!(zoom.percent(), 200, "the change is over");
        // Line 70: back to 100 %; halfway through, a new change starts from
        // the zoom reached and eases the center too.
        zoom.change(160, 120, 100, 10);
        for _ in 0..5 {
            zoom.tick();
        }
        assert_eq!(zoom.percent(), 150);
        zoom.change(0, 0, 300, 4);
        zoom.tick();
        assert_eq!((zoom.center(), zoom.percent()), ((120, 90), 188));
        for _ in 0..3 {
            zoom.tick();
        }
        assert_eq!((zoom.center(), zoom.percent()), ((0, 0), 300));
    }

    #[test]
    fn instant_zooms_and_projection() {
        let mut zoom = MapZoom::default();
        assert_eq!(zoom.project(17, -3), (17, -3), "100 % draws as is");
        zoom.change(160, 120, 200, 0);
        assert_eq!(zoom.percent(), 200, "0 frames apply at once");
        assert_eq!(zoom.project(160, 120), (160, 120), "the center stays");
        assert_eq!(zoom.project(170, 100), (180, 80));
        zoom.change(160, 120, 50, -5);
        assert_eq!(zoom.project(171, 120), (166, 120), "truncated toward 0");
        assert_eq!(zoom.project(149, 120), (154, 120));
    }

    #[test]
    fn percentages_become_offsets() {
        assert_eq!(tone_offset(100), 0);
        assert_eq!(tone_offset(0), -255);
        assert_eq!(tone_offset(30), -178);
        assert_eq!(tone_offset(40), -153);
        assert_eq!(tone_offset(150), 127);
    }

    #[test]
    fn changes_ease_over_the_frames_plus_one() {
        // Sample Game Dungeon event 3: 30 %, 30 %, 40 % over 15 frames.
        let mut tone = ScreenTone::default();
        tone.change([30, 30, 40], 15);
        assert!(tone.is_neutral(), "nothing changes before the first frame");
        // The command's own frame shows the start: the step eases before it
        // counts the frame.
        tone.tick();
        assert!(tone.is_neutral());
        tone.tick();
        assert_eq!(tone.offsets(), [-12, -12, -10]);
        for _ in 0..14 {
            tone.tick();
        }
        assert_eq!(tone.offsets(), [-167, -167, -144]);
        tone.tick();
        assert_eq!(tone.offsets(), [-178, -178, -153]);
        tone.tick();
        assert_eq!(tone.offsets(), [-178, -178, -153], "the change is over");
        // Back to 100 % from where it is: 0 frames still take two.
        tone.change([100; 3], 0);
        tone.tick();
        assert_eq!(tone.offsets(), [-178, -178, -153]);
        tone.tick();
        assert!(tone.is_neutral());
    }

    #[test]
    fn odd_frame_counts_and_16_bit_values() {
        // Frames -1: a zero total, where Game.exe divides by zero; the
        // engine shows the target.
        let mut tone = ScreenTone::default();
        tone.change([0; 3], -1);
        tone.tick();
        assert_eq!(tone.offsets(), [-255; 3]);
        // Fewer frames leave a negative count: the tone stays.
        tone.change([100; 3], -5);
        tone.tick();
        assert_eq!(tone.offsets(), [-255; 3]);
        // Offsets are kept in 16 bits.
        assert_eq!(tone_offset(25_800), -1, "65,535 in 16 bits");
        assert_eq!(tone_offset(13_000), -32_641, "32,895 in 16 bits");
    }

    #[test]
    fn flashes_fade_out_over_the_frames_plus_one() {
        // SampleMapA event 1 "Innkeeper" line 4: `[0x0196C896, 20]`, a
        // flash of 150 %, 200 %, 150 % over 20 frames.
        let mut tone = ScreenTone::default();
        tone.flash([150, 200, 150], 20);
        assert!(tone.is_neutral(), "the tone is untouched");
        assert_eq!(tone.flash_overlay(), Some(([255; 3], 255)));
        // The command's frame is drawn after the step: 20 of 21 frames.
        tone.tick();
        assert_eq!(tone.flash_overlay(), Some(([255; 3], 242)));
        for _ in 0..19 {
            tone.tick();
        }
        assert_eq!(tone.flash_overlay(), Some(([255; 3], 12)));
        tone.tick();
        assert_eq!(tone.flash_overlay(), None, "over");
        // Channels below 100 % darken the color, clamped at 0.
        tone.flash([60, 0, 100], 0);
        assert_eq!(tone.flash_overlay(), Some(([153, 0, 255], 255)));
        tone.tick();
        assert_eq!(tone.flash_overlay(), None, "0 frames show nothing");
        assert!(tone.is_neutral());
    }

    /// Offsets in pixels for 16-pixel tiles, one per tick.
    fn shake_offsets(shake: &mut ScreenShake, ticks: usize) -> Vec<(i32, i32)> {
        (0..ticks)
            .map(|_| {
                shake.tick();
                shake.offset(16)
            })
            .collect()
    }

    #[test]
    fn screen_shakes_swing_and_settle_on_the_last_frame() {
        // SampleMapA event 14 "Effect Lady" line 16: `280 [68, 30]`,
        // strength 4, speed 4, mode 0 (vertical), 30 frames: 31 frames of
        // 1,638-unit steps turning back beyond 2,048.
        let mut shake = ScreenShake::default();
        shake.start(false, 4, 4, 30);
        assert!(shake.is_still(), "nothing moves before the first frame");
        let swing = [12, 25, 12, 0, -12, -25, -12, 0];
        let offsets = shake_offsets(&mut shake, 33);
        for (tick, &(x, y)) in offsets.iter().enumerate().take(30) {
            assert_eq!((x, y), (0, swing[tick % 8]), "tick {}", tick + 1);
        }
        // Frame 31 is the last: a step toward 0 that does not reach it is
        // taken; the next one would cross 0 and stops there.
        assert_eq!(offsets[30], (0, -12));
        assert_eq!(offsets[31..], [(0, 0), (0, 0)]);
        assert!(shake.is_still());
        // Larger tiles shake further: 32 × 3,276 / 2,048.
        shake.start(true, 4, 4, 30);
        shake.tick();
        shake.tick();
        assert_eq!(shake.offset(32), (51, 0));
    }

    #[test]
    fn screen_shakes_stop_by_settling_and_run_on_both_axes() {
        let mut shake = ScreenShake::default();
        shake.start(true, 4, 4, 100);
        shake.start(false, 2, 1, 100);
        shake.tick();
        shake.tick();
        // Vertical: 2 × 4 × 64 / 10 = 51 a frame.
        assert_eq!(shake.offset(16), (25, 0));
        assert_eq!(shake.offset(2048), (3276, 102));
        // Mode 2 zeroes the frames; each axis keeps stepping until a step
        // would reach or cross 0.
        shake.stop();
        shake.tick();
        assert_eq!(shake.offset(2048), (1638, 153));
        shake.tick();
        assert_eq!(shake.offset(2048), (0, 204));
        shake.tick();
        assert_eq!(shake.offset(2048), (0, 255), "still heading away");
        for _ in 0..3 {
            shake.tick();
        }
        // The vertical axis turns back only beyond 4 × 128 = 512, then
        // settles on the way down.
        assert!(!shake.is_still());
        for _ in 0..30 {
            shake.tick();
        }
        assert!(shake.is_still());
        // A shake of 0 frames lasts one frame, which settles at once.
        shake.start(true, 9, 9, 0);
        shake.tick();
        assert!(shake.is_still());
    }

    #[test]
    fn endless_screen_shakes_keep_their_frames() {
        let mut shake = ScreenShake::default();
        shake.start(true, 0, 0, 99_999);
        // 1 × 1 × 64 / 10 = 6 a frame; frames 100,000 never count down.
        for _ in 0..1_000 {
            shake.tick();
        }
        assert!(!shake.is_still());
        assert_eq!(shake.horizontal.remaining, 100_000);
    }
}
