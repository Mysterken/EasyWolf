//! Screen color tone (command 151), confirmed in Game.exe, and map zoom (command 290, target 2;, see [`MapZoom`]).
//!
//! A tone is one offset per channel, red, green, blue: `-255` removes the
//! channel, `0` leaves it, positive values brighten it. Command 151 gives
//! each channel as a percentage `c` (100 unchanged) and stores
//! `(c - 100) × 255 / 100`, truncated. The tone changes from its current
//! value to the new one over the command's frames.
//!
//! Game.exe draws the map with `DxLib`'s draw brightness set to
//! `255 + offset` (at most 255), then, for positive offsets, a second
//! additive pass: a channel `v` becomes
//! `v × (255 + offset) / 255`. Pictures take only the darkening part, and
//! only pictures with negative IDs (Game.dat adjusted version 306 and
//! later).
//!
//! Provisional: the per-frame easing (Game.exe keeps the start, target,
//! remaining and total frames; the code that steps them was not located)
//! follows 290's confirmed color change, `to - (to - from) × remaining /
//! total`, the total being the command's frames + 1.

/// The tone of the screen, eased over time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenTone {
    current: [i32; 3],
    from: [i32; 3],
    to: [i32; 3],
    /// Frames left of the change.
    remaining: u32,
    /// Frames of the whole change.
    total: u32,
}

impl ScreenTone {
    /// The offsets drawn this frame: red, green, blue.
    pub fn offsets(&self) -> [i32; 3] {
        self.current
    }

    /// True when the screen is drawn as it is.
    pub fn is_neutral(&self) -> bool {
        self.current == [0; 3]
    }

    /// Starts changing to `percent` (red, green, blue, 100 unchanged) over
    /// `frames + 1` frames, from the tone shown now.
    pub fn change(&mut self, percent: [i32; 3], frames: u32) {
        self.from = self.current;
        self.to = percent.map(tone_offset);
        self.total = frames.saturating_add(1);
        self.remaining = self.total;
    }

    /// Advances one frame.
    pub fn tick(&mut self) {
        if self.remaining == 0 {
            return;
        }
        self.remaining -= 1;
        let (remaining, total) = (i64::from(self.remaining), i64::from(self.total.max(1)));
        for ((current, &from), &to) in self.current.iter_mut().zip(&self.from).zip(&self.to) {
            let eased = i64::from(to) - (i64::from(to) - i64::from(from)) * remaining / total;
            *current = i32::try_from(eased).unwrap_or(to);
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
/// `(percent - 100) × 255 / 100`, truncated toward 0.
pub fn tone_offset(percent: i32) -> i32 {
    let offset = (i64::from(percent) - 100) * 255 / 100;
    i32::try_from(offset).unwrap_or(if offset < 0 { i32::MIN } else { i32::MAX })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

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
        // Back to 100 % from where it is.
        tone.change([100; 3], 0);
        tone.tick();
        assert!(tone.is_neutral());
    }
}
