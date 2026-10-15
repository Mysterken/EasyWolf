//! Screen transitions: the settings of command 160 "Set Transition" and the transition commands 161 "Prepare Transition (Stop
//! Screen)" and 162 "Execute Transition".
//!
//! Command 160 does not change the screen: it sets how later transitions
//! (map transfers, "Prepare / Execute Transition") are drawn. Game.exe
//! (then on the transition object):
//! - kind `-2` reloads the transition image already chosen and keeps the
//!   frames and the wait flag;
//! - other negative kinds draw no image (the editor shows "[Instant]");
//! - kind `n >= 0` loads the image named by row `n` of `SysDataBase` type
//!   11 "Transition Types" ((0xb, n, 0)`, field 0 "Filename
//!   (Monochrome)"; [`crate::EventWorld::transition_image_file`]).
//!
//! Commands 161 and 162 drive the transition object (see
//! [`ScreenTransition`]): 161 freezes the screen on the frame shown, 162
//! fades from that frame to the live scene over the frames 160 set.

/// Kind `-2`: keep the transition set before, reloading its image.
pub const KEEP_TRANSITION: i32 = -2;

/// `SysDataBase` type "Transition Types", whose rows name the rule images
/// of command 160 (reads it with `0xb`).
pub const TRANSITION_IMAGE_TYPE: i32 = 11;

/// How later screen transitions are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Transition {
    /// The `SysDataBase` row of the transition image; `None` draws none.
    pub image: Option<i32>,
    /// Length of a transition, in frames.
    pub frames: i32,
    /// Whether the event waits for a transition to end ("(Wait)").
    pub wait: bool,
}

impl Transition {
    /// The settings after a command 160 of `kind`, `frames` and `wait`.
    pub fn set(&mut self, kind: i32, frames: i32, wait: bool) {
        if kind == KEEP_TRANSITION {
            return;
        }
        *self = Self {
            image: (kind >= 0).then_some(kind),
            frames,
            wait,
        };
    }
}

/// Lowest value Game.exe's transition countdowns reach.
const COUNTDOWN_FLOOR: i32 = -10;

/// The screen transition under way (Game.exe's transition object ).
///
/// - 161: unless a transition is drawing, the
///   screen freezes (= 1`) and the host keeps the frame it
///   shows (copies the screen into); the scene is
///   not drawn while frozen. While a transition draws, the
///   command waits and runs again next frame.
/// - 162: freezes first when not frozen; waits while a
///   transition draws; else unfreezes and starts drawing: the countdown and the total take the frames of
///   command 160, with its image.
/// - Each frame, after the windows, the countdown drops a
///   frame (not below -10) and the drawn count is one below
///   it. The draw lays the frozen frame over the scene at
///   alpha `drawn · 255 / total` while `drawn >= 0` and the total is
///   positive; otherwise the transition ends (= 0`). So a
///   162 of `n` frames draws `n - 1` blended frames and ends on the
///   `n`-th, counting its own.
/// - While a transition draws and command 160 asked to wait,
///   every event interpreter idles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenTransition {
    /// "Prepare Transition": the screen shows the frame frozen by 161.
    pub frozen: bool,
    run: Option<TransitionRun>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TransitionRun {
    remaining: i32,
    drawn: i32,
    total: i32,
    image: Option<i32>,
}

/// How the frozen frame is laid over the scene this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransitionOverlay {
    /// The frozen frame's alpha, `drawn · 255 / total`.
    pub alpha: u8,
    /// The `SysDataBase` row of the transition image (`None`: a plain
    /// crossfade). Game.exe blends through the image (the
    /// blend graph at border `255 - alpha`, border range 64).
    pub image: Option<i32>,
}

impl ScreenTransition {
    /// Command 161. False while a transition draws: the command waits.
    pub fn prepare(&mut self) -> bool {
        if self.run.is_some() {
            return false;
        }
        self.frozen = true;
        true
    }

    /// Command 162 with the settings of command 160. False while a
    /// transition draws: the command waits.
    pub fn execute(&mut self, settings: &Transition) -> bool {
        if !self.frozen {
            self.prepare();
        }
        if self.run.is_some() {
            return false;
        }
        self.frozen = false;
        self.run = Some(TransitionRun {
            remaining: settings.frames,
            drawn: settings.frames,
            total: settings.frames,
            image: settings.image,
        });
        true
    }

    /// Whether a transition is drawing.
    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// Whether event interpreters idle this frame: a transition draws and
    /// command 160 set "(Wait)".
    pub fn holds_events(&self, settings: &Transition) -> bool {
        settings.wait && self.is_running()
    }

    /// One frame: the countdown, then the draw's end test.
    pub fn tick(&mut self) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        run.remaining = run.remaining.saturating_sub(1).max(COUNTDOWN_FLOOR);
        run.drawn = run.remaining.saturating_sub(1).max(COUNTDOWN_FLOOR);
        if run.drawn < 0 || run.total <= 0 {
            self.run = None;
        }
    }

    /// The frozen frame over the scene this frame, while a transition
    /// draws.
    pub fn overlay(&self) -> Option<TransitionOverlay> {
        let run = self.run?;
        let alpha = i64::from(run.drawn) * 255 / i64::from(run.total.max(1));
        Some(TransitionOverlay {
            alpha: u8::try_from(alpha.clamp(0, 255)).unwrap_or(u8::MAX),
            image: run.image,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn kinds_choose_an_image_or_keep_the_settings() {
        let mut transition = Transition::default();
        transition.set(3, 20, false);
        assert_eq!(
            transition,
            Transition {
                image: Some(3),
                frames: 20,
                wait: false
            }
        );
        transition.set(KEEP_TRANSITION, 5, true);
        assert_eq!(transition.frames, 20, "-2 keeps what was set");
        // Sample Game CE 48 line 162: no image, 10 frames, wait.
        transition.set(-1, 10, true);
        assert_eq!(
            transition,
            Transition {
                image: None,
                frames: 10,
                wait: true
            }
        );
    }

    #[test]
    fn prepare_freezes_and_execute_fades_over_the_frames() {
        let settings = Transition {
            image: None,
            frames: 4,
            wait: true,
        };
        let mut screen = ScreenTransition::default();
        assert!(screen.prepare());
        assert!(screen.frozen && !screen.is_running());
        assert!(screen.execute(&settings));
        assert!(!screen.frozen && screen.holds_events(&settings));
        // The countdown runs after the event's frame: 4 frames, 3 drawn
        // blended (2, 1, 0 of 4), ended on the 4th.
        let mut alphas = Vec::new();
        for _ in 0..4 {
            screen.tick();
            alphas.push(screen.overlay().map(|o| o.alpha));
        }
        assert_eq!(alphas, [Some(127), Some(63), Some(0), None]);
        assert!(!screen.is_running());
    }

    #[test]
    fn transitions_wait_for_the_one_drawing() {
        let settings = Transition {
            image: Some(2),
            frames: 2,
            wait: false,
        };
        let mut screen = ScreenTransition::default();
        // 162 without 161 freezes first.
        assert!(screen.execute(&settings));
        assert!(!screen.holds_events(&settings), "no (Wait)");
        assert_eq!(screen.overlay().map(|o| o.image), Some(Some(2)));
        assert!(!screen.prepare(), "161 waits");
        assert!(!screen.execute(&settings), "162 waits");
        screen.tick();
        screen.tick();
        assert!(screen.prepare());
        // 0 frames: ends on its own frame.
        let instant = Transition {
            frames: 0,
            ..settings
        };
        assert!(screen.execute(&instant));
        screen.tick();
        assert!(!screen.is_running());
    }
}
