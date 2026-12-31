//! Between choosing a game and its end: the loading screen until it is up, and the shelf
//! coming back when it closes or does not start.

use super::*;
use crate::ready::Outcome;

impl Shelf {
    /// Puts up the loading screen of the game of `slug`.
    pub(super) fn show_starting(&mut self, slug: &str) {
        let at = self.games.iter().position(|game| game.slug == slug);
        self.screen.set_loading(at);
    }

    /// Takes the loading screen down.
    pub(super) fn end_starting(&mut self) {
        self.screen.set_loading(None);
    }

    /// Says in the library why the game just chosen did not start.
    pub(super) fn start_failed(&mut self, reason: &str) {
        self.game_closed(true);
        self.screen.set_message(Some(reason), false);
    }
}

impl ShelfApp {
    /// Brings the shelf back once the game has ended.
    pub(super) fn watch_the_game(&mut self) {
        let Some(child) = &mut self.running else {
            return;
        };
        let ran_well = match child.try_wait() {
            Ok(None) => return,
            Ok(Some(status)) => status.success(),
            Err(_) => false,
        };
        // What the game said before it ended counts.
        if self.watch_the_start() {
            return;
        }
        self.running = None;
        self.waiting = None;
        self.shelf.end_starting();
        self.shelf.game_closed(ran_well);
        if let Some(window) = &self.window {
            window.set_visible(true);
            window.focus_window();
            window.request_redraw();
        }
    }

    /// Puts the shelf out of sight once the game it started is up. The window is only hidden,
    /// never raised or focused, so the game's window keeps both. A game that says why it did
    /// not start leaves the shelf in sight with the reason; `true` then.
    pub(super) fn watch_the_start(&mut self) -> bool {
        let Some(outcome) = self
            .waiting
            .as_ref()
            .and_then(|waiting| waiting.outcome(Instant::now()))
        else {
            return false;
        };
        self.waiting = None;
        self.shelf.end_starting();
        match outcome {
            Outcome::Over => {
                if let Some(window) = &self.window {
                    window.set_visible(false);
                }
                false
            }
            Outcome::Failed(reason) => {
                // It ends as soon as it has said so.
                if let Some(mut game) = self.running.take()
                    && let Err(error) = game.wait()
                {
                    log::warn!("the game that did not start was not waited for: {error}");
                }
                self.shelf.start_failed(&reason);
                self.redraw();
                true
            }
        }
    }
}
