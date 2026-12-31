//! Which way up the blank app asks to be. The launcher follows the device like any app; a game,
//! from the moment it is being read, is in landscape unless the phone's auto-rotate is on. An APK
//! packaged with a game declares its own orientation and ignores these requests
//! (`RotationFollower.java`).

use super::{MobileApp, Mode};

/// `ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE`: landscape, turned the way the phone is
/// held, even while auto-rotate is off.
pub(super) const SENSOR_LANDSCAPE: i32 = 6;
/// `ActivityInfo.SCREEN_ORIENTATION_FULL_USER`: any way up while auto-rotate is on, the way the
/// phone is locked while it is off. The manifest of the blank app declares it (`fullUser`).
pub(super) const FULL_USER: i32 = 13;

/// What the screen shows, as far as the orientation cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shown {
    /// The library and what opens from it.
    Launcher,
    /// A game, its drawer and settings included, or one being read.
    Game,
}

/// The orientation asked for while `shown`, with the phone's auto-rotate as `auto_rotate`.
pub(super) const fn requested(shown: Shown, auto_rotate: bool) -> i32 {
    match (shown, auto_rotate) {
        (Shown::Game, false) => SENSOR_LANDSCAPE,
        (Shown::Game, true) | (Shown::Launcher, _) => FULL_USER,
    }
}

impl MobileApp {
    /// Tells the activity the orientations of what the screen shows now, when that changed. It
    /// picks between the two as the auto-rotate switch says.
    pub(super) fn sync_orientation(&mut self) {
        let shown = if matches!(self.mode, Mode::Game) || self.start_job.is_some() {
            Shown::Game
        } else {
            Shown::Launcher
        };
        if self.orientation_shown == Some(shown) {
            return;
        }
        if let Some(picker) = &self.picker {
            picker.set_orientation_rule(requested(shown, false), requested(shown, true));
            self.orientation_shown = Some(shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launcher_follows_the_device_and_a_game_is_landscape_while_auto_rotate_is_off() {
        assert_eq!(requested(Shown::Launcher, false), FULL_USER);
        assert_eq!(requested(Shown::Launcher, true), FULL_USER);
        assert_eq!(requested(Shown::Game, false), SENSOR_LANDSCAPE);
        assert_eq!(requested(Shown::Game, true), FULL_USER);
    }
}
