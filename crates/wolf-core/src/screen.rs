//! Screen color tone and flash (command 151), confirmed in Game.exe (stepped ), map zoom (command
//! 290, target 2;, see [`MapZoom`]) and the screen shake
//! (command 280;, see [`ScreenShake`]).
//!
//! A tone is one offset per channel, red, green, blue: `-255` removes the
//! channel, `0` leaves it, positive values brighten it. Command 151 gives
//! each channel as a percentage `c` (100 unchanged) and stores
//! `(c - 100) × 255 / 100`, truncated, in 16 bits. The tone changes from its
//! current value to the new one over the command's frames + 1.
//!
//! Game.exe draws the map with `DxLib`'s draw brightness set to
//! `255 + offset` (at most 255), then, for positive offsets, a second
//! additive pass: a channel `v` becomes
//! `v × (255 + offset) / 255`. Pictures take only the darkening part, and
//! only pictures with negative IDs (Game.dat adjusted version 306 and
//! later).
//!
//! With header bit 24, "(Flash)" in the editor, command 151 flashes the
//! screen instead ([`ScreenTone::flash`]): it keeps the color
//! `(c - 100) × 255 / 100 + 255` per channel and counts the flash's frames
//! down; while frames remain, the frame fills the screen with
//! that color (each channel clamped to 0..=255, `DrawBox`)
//! alpha-blended at `remaining × 255 / total` (mode 1), after
//! the map and pictures and before the message windows.
//!
//! Both live in the screen object (=).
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

    /// The flash drawn this frame over the screen: its color and its alpha, or `None` when no flash shows.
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
            for i in 0..3 {
                let (start, target) = (i32::from(self.start[i]), i32::from(self.target[i]));
                // Game.exe divides by a zero total (frames -1) and faults;
                // the engine shows the target instead.
                let eased = (start - target)
                    .checked_mul(remaining)
                    .and_then(|product| product.checked_div(total))
                    .unwrap_or(0);
                self.current[i] = low16(eased).wrapping_add(self.target[i]);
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

/// The map's zoom (command 290, target 2), confirmed in Game.exe: the setter on the map object and the per-frame step in the
/// map update .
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

    /// Starts zooming to `percent` around `(x, y)` over `frames` frames
    /// ((x, y, zoom, frames)`); command 290 passes `percent` at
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
        self.remaining -= 1;
        if self.remaining <= 0 {
            self.from[2] = self.to[2];
        }
        for i in 0..3 {
            self.current[i] = eased(self.to[i], self.from[i], self.remaining, self.total);
        }
    }

    /// Where screen point `(x, y)` of the unzoomed map is drawn.
    pub fn project(&self, x: i32, y: i32) -> (i32, i32) {
        let [cx, cy, zoom] = self.current.map(i64::from);
        let scale = |p: i32, c: i64| {
            let p = i64::from(p);
            i32::try_from(p + (p - c) * (zoom - 100) / 100).unwrap_or(i32::MAX)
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

    /// One frame of (Game.exe divides the step by its frame-skip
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
            self.remaining -= 1;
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

/// The screen shake (command 280), confirmed in Game.exe: the handler, the setter and the per-frame step in
/// the map update (before the map's zoom and the
/// events)..
///
/// The vertical and horizontal shakes are separate (mode 0 "Vert. Shake"
/// moves the screen up and down, mode 1 "Horz. Shake" left and right) and
/// can run together. Each axis swings its offset by `2^speed × 2^strength
/// × 64 / 10` units a frame (truncated) and turns back once beyond
/// `±2^strength × 128`; the map and its characters are drawn
/// `tile size × offset / 2048` pixels away (kept and added to every character's screen position). With 16-pixel tiles a strength of `s` reaches about `2^s`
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

/// `to - (to - from) × remaining / total`, truncated; `to` when `total` is 0.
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

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn tone_and_flash_count_down_by_the_frame_step() {
        // the frames left drop by the frame step, 2 at 30 frames a second.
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
        // The command's own frame shows the start: the original eases before it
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
