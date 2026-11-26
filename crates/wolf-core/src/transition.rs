//! Screen transitions: the settings of command 160 "Set Transition"
//! And the transition commands 161 "Prepare Transition (Stop
//! Screen)" and 162 "Execute Transition".
//!
//! Command 160 does not change the screen: it sets how later transitions
//! (map transfers, "Prepare / Execute Transition") are drawn. In Game.exe:
//! - kind `-2` reloads the transition image already chosen and keeps the
//!   frames and the wait flag;
//! - other negative kinds draw no image (the editor shows "`Instant`");
//! - kind `n >= 0` loads the image named by row `n` of `SysDataBase` type
//!   11 "Transition Types" (field 0 "Filename
//!   (Monochrome)"; [`crate::EventWorld::transition_image_file`]).
//!
//! Commands 161 and 162 drive the transition object (see
//! [`ScreenTransition`]): 161 freezes the screen on the frame shown, 162
//! fades from that frame to the live scene over the frames 160 set.

/// Kind `-2`: keep the transition set before, reloading its image.
pub const KEEP_TRANSITION: i32 = -2;

/// `SysDataBase` type "Transition Types", whose rows name the rule images
/// of command 160.
pub const TRANSITION_IMAGE_TYPE: i32 = 11;

/// How later screen transitions are drawn. Before any command 160 they
/// are the transition object's constructor settings: 20 frames, no
/// image, no wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    /// The `SysDataBase` row of the transition image; `None` draws none.
    pub image: Option<i32>,
    /// Length of a transition, in frames.
    pub frames: i32,
    /// Whether the event waits for a transition to end ("(Wait)").
    pub wait: bool,
}

/// Frames of a transition before command 160 sets any.
const DEFAULT_TRANSITION_FRAMES: i32 = 20;

impl Default for Transition {
    fn default() -> Self {
        Self {
            image: None,
            frames: DEFAULT_TRANSITION_FRAMES,
            wait: false,
        }
    }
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

/// The screen transition under way (Game.exe's transition object).
///
/// - 161: unless a transition is drawing, the
///   screen freezes and the host keeps the frame it
///   shows (Game.exe copies the screen into a graph of its own); the scene is
///   not drawn while frozen. While a transition draws, the
///   command waits and runs again next frame.
/// - 162: freezes first when not frozen; waits while a
///   transition draws; else unfreezes and starts drawing: the countdown
///   and the total take the frames of
///   command 160, with its image.
/// - Each frame, after the windows, the countdown drops a
///   frame (not below -10) and the drawn count is one below
///   it. The draw lays the frozen frame over the scene at
///   alpha `drawn · 255 / total` while `drawn >= 0` and the total is
///   positive; otherwise the transition ends. So a
///   162 of `n` frames draws `n - 1` blended frames and ends on the
///   `n`-th, counting its own.
/// - While a transition draws and command 160 asked to wait,
///   every event interpreter idles, and the hero neither
///   walks nor checks the action key.
/// - Command 130 with transition mode 1 or 2 copies
///   the screen and starts drawing as 162 does, unless a transition draws.
///   Mode 2 also sets the transition's "fade" flag: the run hides the scene
///   (only the transition is drawn, over the cleared screen)
///   and holds events and the hero like "(Wait)". When it ends,
///   the flag clears, the cleared screen is copied and a
///   second run of the same length fades it out over the new map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenTransition {
    /// "Prepare Transition": the screen shows the frame frozen by 161.
    pub frozen: bool,
    /// Command 130 mode 2: the first of two runs is drawing.
    map_transfer_wait: bool,
    /// What the host must copy into the frozen frame this frame.
    capture: Option<ScreenCapture>,
    run: Option<TransitionRun>,
}

/// A copy of the screen the transition object takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenCapture {
    /// The frame last shown (command 130's start).
    Shown,
    /// The cleared screen, with nothing drawn (command 130 mode 2's second
    /// run).
    Cleared,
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
        // Game.exe copies the screen as it freezes it.
        self.capture = Some(ScreenCapture::Shown);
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

    /// Command 130 with transition mode 1 (`wait` false) or 2 (`wait`
    /// true), with the settings of command 160. Mode 2's flag is set even
    /// while a transition draws; then nothing else changes.
    pub fn start_map_transfer(&mut self, settings: &Transition, wait: bool) {
        self.map_transfer_wait |= wait;
        if self.run.is_some() {
            return;
        }
        self.frozen = false;
        self.capture = Some(ScreenCapture::Shown);
        self.run = Some(TransitionRun {
            remaining: settings.frames,
            drawn: settings.frames,
            total: settings.frames,
            image: settings.image,
        });
    }

    /// Whether event interpreters idle this frame: a transition draws and
    /// command 160 set "(Wait)", or command 130 mode 2's first run draws.
    pub fn holds_events(&self, settings: &Transition) -> bool {
        self.is_running() && (settings.wait || self.map_transfer_wait)
    }

    /// Whether the scene, pictures and windows are left undrawn this frame:
    /// command 130 mode 2's flag is set.
    pub fn hides_scene(&self) -> bool {
        self.map_transfer_wait
    }

    /// The copy of the screen the host must take into the frozen frame
    /// this frame, once.
    pub fn take_capture(&mut self) -> Option<ScreenCapture> {
        self.capture.take()
    }

    /// One frame: the countdown, then the draw's end test,
    /// where command 130 mode 2 starts its second run.
    pub fn tick(&mut self) {
        self.tick_by(1);
    }

    /// [`Self::tick`] with the countdown falling by `frame_step`
    /// (`60 / fps`).
    pub fn tick_by(&mut self, frame_step: u32) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        let step = i32::try_from(frame_step.max(1)).unwrap_or(i32::MAX);
        run.remaining = run.remaining.saturating_sub(step).max(COUNTDOWN_FLOOR);
        run.drawn = run.remaining.saturating_sub(step).max(COUNTDOWN_FLOOR);
        if run.drawn < 0 || run.total <= 0 {
            if self.map_transfer_wait {
                self.map_transfer_wait = false;
                self.frozen = false;
                self.capture = Some(ScreenCapture::Cleared);
                run.remaining = run.total;
                run.drawn = run.total;
            } else {
                self.run = None;
            }
        }
    }

    /// The frozen frame over the scene this frame, while a transition
    /// draws.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "an `i32` widened to `i64` times 255 cannot overflow, and the divisor is at least 1"
    )]
    pub fn overlay(&self) -> Option<TransitionOverlay> {
        let run = self.run?;
        let alpha = i64::from(run.drawn) * 255 / i64::from(run.total.max(1));
        Some(TransitionOverlay {
            alpha: u8::try_from(alpha.clamp(0, 255)).unwrap_or(u8::MAX),
            image: run.image,
        })
    }
}

crate::savestate::codec::persist_struct!(TransitionRun {
    remaining,
    drawn,
    total,
    image
});
crate::savestate::codec::persist_struct!(ScreenTransition {
    frozen,
    map_transfer_wait,
    capture,
    run
});

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_default_settings_are_the_transition_objects_constructor() {
        // 20 frames, no image, no wait, before any command 160.
        assert_eq!(
            Transition::default(),
            Transition {
                image: None,
                frames: 20,
                wait: false
            }
        );
    }

    #[test]
    fn a_fading_map_transfer_without_command_160_holds_events_for_20_frames() {
        let mut screen = ScreenTransition::default();
        screen.start_map_transfer(&Transition::default(), true);
        let mut held = 0;
        while screen.holds_events(&Transition::default()) && held < 100 {
            held += 1;
            screen.tick();
        }
        assert_eq!(held, 20);
    }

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
        assert_eq!(
            screen.take_capture(),
            Some(ScreenCapture::Shown),
            "161 copies the shown frame as the screen freezes"
        );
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
    fn the_countdown_drops_by_the_frame_step() {
        // both the frames left and the frame drawn
        // fall by the frame step. 8 frames at a step of 2 are 4 ticks.
        let settings = Transition {
            image: None,
            frames: 8,
            wait: true,
        };
        let mut screen = ScreenTransition::default();
        assert!(screen.execute(&settings));
        let mut alphas = Vec::new();
        for _ in 0..4 {
            screen.tick_by(2);
            alphas.push(screen.overlay().map(|o| o.alpha));
        }
        // Drawn 4, 2, 0 of 8, ended on the 4th tick.
        assert_eq!(alphas, [Some(127), Some(63), Some(0), None]);
        assert!(!screen.is_running());
        // A step above the frames ends it at once.
        let mut quick = ScreenTransition::default();
        quick.execute(&settings);
        quick.tick_by(60);
        assert!(!quick.is_running());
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

    #[test]
    fn map_transfers_fade_directly_or_through_the_cleared_screen() {
        let settings = Transition {
            image: None,
            frames: 3,
            wait: false,
        };
        // Mode 1: the shown frame fades over the new map; events go on.
        let mut screen = ScreenTransition::default();
        screen.start_map_transfer(&settings, false);
        assert_eq!(screen.take_capture(), Some(ScreenCapture::Shown));
        assert_eq!(screen.take_capture(), None, "taken once");
        assert!(!screen.holds_events(&settings) && !screen.hides_scene());
        let mut alphas = Vec::new();
        for _ in 0..3 {
            screen.tick();
            alphas.push(screen.overlay().map(|o| o.alpha));
        }
        assert_eq!(alphas, [Some(85), Some(0), None]);
        // Mode 2: a first run over the cleared screen holds the events,
        // then a second fades the cleared screen out over the new map.
        screen.start_map_transfer(&settings, true);
        assert_eq!(screen.take_capture(), Some(ScreenCapture::Shown));
        let mut frames = Vec::new();
        for _ in 0..6 {
            screen.tick();
            frames.push((
                screen.overlay().map(|o| o.alpha),
                screen.hides_scene(),
                screen.holds_events(&settings),
                screen.take_capture(),
            ));
        }
        assert_eq!(
            frames,
            [
                (Some(85), true, true, None),
                (Some(0), true, true, None),
                (Some(255), false, false, Some(ScreenCapture::Cleared)),
                (Some(85), false, false, None),
                (Some(0), false, false, None),
                (None, false, false, None),
            ]
        );
        // While a transition draws, mode 2 only sets its flag: the
        // running one gets a second run.
        assert!(screen.execute(&settings));
        // 162 without a 161 freezes and copies the screen itself.
        assert_eq!(screen.take_capture(), Some(ScreenCapture::Shown));
        screen.start_map_transfer(&settings, true);
        assert_eq!(screen.take_capture(), None);
        for _ in 0..3 {
            screen.tick();
        }
        assert_eq!(screen.take_capture(), Some(ScreenCapture::Cleared));
        assert!(screen.is_running());
    }
}
