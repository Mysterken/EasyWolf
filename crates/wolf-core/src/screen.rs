//! Screen color tone (command 151), confirmed in Game.exe.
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
