//! Between choosing a game and its end: the loading screen until it is up, and the shelf
//! coming back when it closes or does not start.

use super::*;
use crate::ready::Outcome;
use std::process::Child;

/// Stops a game still on its loading screen when the library is closed: it would otherwise
/// open a window after the player left. A game already up is left to play.
pub(super) fn stop_if_starting(waiting: &mut Option<Waiting>, running: &mut Option<Child>) {
    if waiting.take().is_some()
        && let Some(mut game) = running.take()
        && let Err(error) = game.kill().and_then(|()| game.wait().map(drop))
    {
        log::warn!("the game that was starting was not stopped: {error}");
    }
}

impl Shelf {
    /// Puts up the loading screen of the game of `slug`.
    pub(super) fn show_starting(&mut self, slug: &str) {
        let at = self.games.iter().position(|game| game.slug == slug);
        self.starting = at.map_or_else(String::new, |at| self.games[at].title.clone());
        self.screen.set_loading(at);
    }

    /// Takes the loading screen down.
    pub(super) fn end_starting(&mut self) {
        self.screen.set_loading(None);
    }

    /// Says in the library which game did not start and why.
    pub(super) fn start_failed(&mut self, reason: &str) {
        let said = self.not_started(reason);
        self.game_closed(true);
        self.screen.set_message(Some(&said), false);
    }

    /// `reason` with the name of the game that was starting, when one is known.
    pub(super) fn not_started(&self, reason: &str) -> String {
        if self.starting.is_empty() {
            reason.to_owned()
        } else {
            format!("{}: {reason}", self.starting)
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that stays for half a minute unless it is stopped.
    fn lasting() -> Child {
        let (program, arguments): (&str, &[&str]) = if cfg!(windows) {
            ("ping", &["-n", "30", "127.0.0.1"])
        } else {
            ("sleep", &["30"])
        };
        std::process::Command::new(program)
            .args(arguments)
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("a program that lasts")
    }

    #[test]
    fn closing_on_the_loading_screen_stops_the_game() {
        let mut waiting = Some(Waiting::new(Instant::now()));
        let mut running = Some(lasting());
        stop_if_starting(&mut waiting, &mut running);
        assert!(waiting.is_none() && running.is_none());
    }

    #[test]
    fn closing_after_the_game_is_up_leaves_it_running() {
        let mut waiting = None;
        let mut running = Some(lasting());
        stop_if_starting(&mut waiting, &mut running);
        let mut game = running.expect("still held");
        assert!(matches!(game.try_wait(), Ok(None)));
        game.kill().and_then(|()| game.wait()).expect("stopped");
    }
}
