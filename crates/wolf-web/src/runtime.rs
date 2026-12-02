// crates/wolf-web/src/runtime.rs
//! How the page behaves out of focus and at exit, as a pack's `[runtime]` table asks
//! (`mute_on_unfocus`, `pause_on_unfocus`, `confirm_on_exit`). Plain data in and out: the page's
//! focus and visibility go in, what to do about them comes out, so it runs under `cargo test`;
//! the runner applies the answers (the audio's master gain, the tick loop, the `beforeunload`
//! guard).

use wolf_host::pack_config::RuntimeBehaviorPolicy;

/// Whether the page is focused and shown, and what the pack's policy makes of that.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRuntime {
    policy: RuntimeBehaviorPolicy,
    focused: bool,
    visible: bool,
}

impl PageRuntime {
    /// A page in the given state, under `policy`.
    pub const fn new(policy: RuntimeBehaviorPolicy, focused: bool, visible: bool) -> Self {
        Self {
            policy,
            focused,
            visible,
        }
    }

    /// The window gained (`true`) or lost (`false`) the focus (`focus` / `blur`).
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// The tab became visible (`true`) or hidden (`false`) (`visibilitychange`).
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// The page is out of focus or hidden: the player is not looking at it.
    pub const fn away(&self) -> bool {
        !self.focused || !self.visible
    }

    /// The sound is to be silent now: the pack mutes out of focus and the page is away.
    pub const fn muted(&self) -> bool {
        self.policy.mute_on_unfocus && self.away()
    }

    /// The game is to stand still now: the pack pauses out of focus and the page is away.
    pub const fn paused(&self) -> bool {
        self.policy.pause_on_unfocus && self.away()
    }

    /// Whether closing the page asks first: the pack wants it and a game is running.
    pub const fn confirms_exit(&self, game_running: bool) -> bool {
        self.policy.confirm_on_exit && game_running
    }

    /// Whether the page needs a `beforeunload` listener at all (one costs some browsers their
    /// back/forward cache, so a pack that never asks has none).
    pub const fn wants_exit_guard(&self) -> bool {
        self.policy.confirm_on_exit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn policy(mute: bool, pause: bool, confirm: bool) -> RuntimeBehaviorPolicy {
        RuntimeBehaviorPolicy {
            mute_on_unfocus: mute,
            pause_on_unfocus: pause,
            confirm_on_exit: confirm,
        }
    }

    #[test]
    fn a_focused_visible_page_is_never_muted_or_paused() {
        let page = PageRuntime::new(policy(true, true, true), true, true);
        assert!(!page.away());
        assert!(!page.muted());
        assert!(!page.paused());
    }

    #[test]
    fn losing_the_focus_mutes_and_pauses_as_the_pack_asks() {
        let mut page = PageRuntime::new(policy(true, false, false), true, true);
        page.set_focused(false);
        assert!(page.muted(), "mute_on_unfocus");
        assert!(!page.paused(), "pause_on_unfocus is off");
        let mut page = PageRuntime::new(policy(false, true, false), true, true);
        page.set_focused(false);
        assert!(!page.muted());
        assert!(page.paused());
    }

    #[test]
    fn a_hidden_tab_counts_as_away_even_with_the_focus() {
        let mut page = PageRuntime::new(policy(true, true, false), true, true);
        page.set_visible(false);
        assert!(page.away());
        assert!(page.muted() && page.paused());
    }

    #[test]
    fn the_sound_and_the_game_come_back_only_when_the_page_is_focused_and_shown() {
        let mut page = PageRuntime::new(policy(true, true, false), false, false);
        assert!(page.muted() && page.paused());
        page.set_focused(true);
        assert!(page.muted(), "still hidden");
        page.set_visible(true);
        assert!(!page.muted() && !page.paused());
    }

    #[test]
    fn a_pack_that_asks_for_nothing_changes_nothing_when_away() {
        let page = PageRuntime::new(policy(false, false, false), false, false);
        assert!(page.away());
        assert!(!page.muted() && !page.paused());
        assert!(!page.wants_exit_guard());
        assert!(!page.confirms_exit(true));
    }

    #[test]
    fn closing_asks_only_for_a_running_game_under_a_pack_that_wants_it() {
        let page = PageRuntime::new(policy(false, false, true), true, true);
        assert!(page.wants_exit_guard());
        assert!(page.confirms_exit(true));
        assert!(
            !page.confirms_exit(false),
            "a game that ended may be closed"
        );
        let page = PageRuntime::new(policy(true, true, false), true, true);
        assert!(!page.confirms_exit(true));
    }
}
