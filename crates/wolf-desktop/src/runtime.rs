// crates/wolf-desktop/src/runtime.rs
//! How the desktop window behaves out of focus and at exit, as a pack's `[runtime]` table asks
//! (`mute_on_unfocus`, `pause_on_unfocus`, `confirm_on_exit`). Plain data in and out, so it runs
//! under `cargo test`: the window's focus and close requests go in, what to do about them comes
//! out, and [`crate::app`] applies the answers (the master volume, the tick loop, the title note).

use std::time::{Duration, Instant};

use wolf_host::pack_config::RuntimeBehaviorPolicy;

/// How long a first close request stays armed: a second one inside it closes the window.
pub const EXIT_CONFIRM_WINDOW: Duration = Duration::from_secs(3);

/// What a close request of the window comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAnswer {
    /// Close the window now.
    Close,
    /// Ask first: the window stays, and a second request within [`EXIT_CONFIRM_WINDOW`] closes it.
    Ask,
}

/// Whether the window is focused, and the close request it is waiting on, under the pack's policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowRuntime {
    policy: RuntimeBehaviorPolicy,
    focused: bool,
    /// When the first close request of an ask was made.
    close_asked_at: Option<Instant>,
}

impl WindowRuntime {
    /// A focused window under `policy`.
    pub const fn new(policy: RuntimeBehaviorPolicy) -> Self {
        Self {
            policy,
            focused: true,
            close_asked_at: None,
        }
    }

    /// The window gained (`true`) or lost (`false`) the focus.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// The sound is to be silent now: the pack mutes out of focus and the window is not focused.
    pub const fn muted(&self) -> bool {
        self.policy.mute_on_unfocus && !self.focused
    }

    /// The game is to stand still now: the pack pauses out of focus and the window is not focused.
    pub const fn paused(&self) -> bool {
        self.policy.pause_on_unfocus && !self.focused
    }

    /// A close request at `now`, with `game_running` set while a game is playing. Without
    /// `confirm_on_exit` (or with no game running) it closes; with it, the first request asks and
    /// a second one inside [`EXIT_CONFIRM_WINDOW`] closes. An ask that was not answered in time
    /// lapses: the next request asks again.
    pub fn request_close(&mut self, game_running: bool, now: Instant) -> CloseAnswer {
        if !(self.policy.confirm_on_exit && game_running) {
            return CloseAnswer::Close;
        }
        let armed = self
            .close_asked_at
            .is_some_and(|asked| now.saturating_duration_since(asked) <= EXIT_CONFIRM_WINDOW);
        if armed {
            self.close_asked_at = None;
            CloseAnswer::Close
        } else {
            self.close_asked_at = Some(now);
            CloseAnswer::Ask
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const fn policy(mute: bool, pause: bool, confirm: bool) -> RuntimeBehaviorPolicy {
        RuntimeBehaviorPolicy {
            mute_on_unfocus: mute,
            pause_on_unfocus: pause,
            confirm_on_exit: confirm,
        }
    }

    #[test]
    fn a_focused_window_is_never_muted_or_paused() {
        let window = WindowRuntime::new(policy(true, true, false));
        assert!(!window.muted());
        assert!(!window.paused());
    }

    #[test]
    fn losing_the_focus_mutes_and_pauses_as_the_pack_asks() {
        let mut window = WindowRuntime::new(policy(true, false, false));
        window.set_focused(false);
        assert!(window.muted(), "mute_on_unfocus");
        assert!(!window.paused(), "pause_on_unfocus is off");
        window.set_focused(true);
        assert!(!window.muted());

        let mut window = WindowRuntime::new(policy(false, true, false));
        window.set_focused(false);
        assert!(!window.muted());
        assert!(window.paused());
        window.set_focused(true);
        assert!(!window.paused(), "the game resumes with the focus");

        let mut window = WindowRuntime::new(policy(false, false, false));
        window.set_focused(false);
        assert!(
            !window.muted() && !window.paused(),
            "a pack that asks for neither"
        );
    }

    #[test]
    fn a_pack_that_never_asks_closes_at_the_first_request() {
        let mut window = WindowRuntime::new(policy(false, false, false));
        assert_eq!(
            window.request_close(true, Instant::now()),
            CloseAnswer::Close
        );
    }

    #[test]
    fn confirm_on_exit_asks_once_and_the_second_request_inside_the_window_closes() {
        let mut window = WindowRuntime::new(policy(false, false, true));
        let start = Instant::now();
        assert_eq!(window.request_close(true, start), CloseAnswer::Ask);
        assert_eq!(
            window.request_close(true, start + Duration::from_secs(1)),
            CloseAnswer::Close
        );
        assert_eq!(
            window.request_close(true, start + Duration::from_secs(2)),
            CloseAnswer::Ask,
            "a closed ask does not stay armed"
        );
    }

    #[test]
    fn an_unanswered_ask_lapses_and_the_next_request_asks_again() {
        let mut window = WindowRuntime::new(policy(false, false, true));
        let start = Instant::now();
        assert_eq!(window.request_close(true, start), CloseAnswer::Ask);
        let late = start + EXIT_CONFIRM_WINDOW + Duration::from_millis(1);
        assert_eq!(window.request_close(true, late), CloseAnswer::Ask);
        assert_eq!(
            window.request_close(true, late + Duration::from_millis(10)),
            CloseAnswer::Close
        );
    }

    #[test]
    fn with_no_game_running_a_close_never_asks() {
        let mut window = WindowRuntime::new(policy(false, false, true));
        assert_eq!(
            window.request_close(false, Instant::now()),
            CloseAnswer::Close
        );
    }
}
