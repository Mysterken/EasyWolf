//! Screen transition settings (command 160 "Set Transition").
//!
//! Command 160 does not change the screen: it sets how later transitions
//! (map transfers, "Prepare / Execute Transition") are drawn. Game.exe
//! (then on the transition object):
//! - kind `-2` reloads the transition image already chosen and keeps the
//!   frames and the wait flag;
//! - other negative kinds draw no image (the editor shows "[Instant]");
//! - kind `n >= 0` loads the image named by `SysDataBase` row `n` (the
//!   list reads with `0xb`; not decoded here).
//!
//! Transitions are not drawn yet; the settings are kept for when they are.

/// Kind `-2`: keep the transition set before, reloading its image.
pub const KEEP_TRANSITION: i32 = -2;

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
}
