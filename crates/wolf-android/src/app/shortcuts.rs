//! Home screen shortcuts in the running app: making one from a game's sheet, opening the game
//! one asks for, and keeping those on the home screen in step with the library.

use super::*;
use crate::shortcuts::{Refusal, find, shortcut_of};

/// What a removed game's shortcut says when it is tapped.
const REMOVED: &str = "This game was removed from EasyWolf. Add it again to use this icon.";

impl MobileApp {
    /// Takes what a shortcut asked for and what the player answered. Called before each frame.
    pub(super) fn poll_shortcut(&mut self) {
        // A packaged game has no library, and no shortcuts.
        if self.library.is_none() {
            return;
        }
        let Some(picker) = self.picker.clone() else {
            return;
        };
        if let Some(asked) = picker.take_shortcut() {
            self.shortcut_wanted = Some(asked);
        }
        if self.switch_to.is_some()
            && let Some(leave) = picker.take_switch_answer()
        {
            let next = self.switch_to.take();
            if leave {
                self.shortcut_wanted = next;
                self.show_library();
            } else {
                self.audio.resume();
            }
        }
        // A game being read is let finish first, so that a second tap finds it running.
        if self.start_job.is_none()
            && let Some(slug) = self.shortcut_wanted.take()
        {
            self.open_shortcut(&slug);
        }
    }

    fn open_shortcut(&mut self, slug: &str) {
        match self.mode {
            Mode::Game => self.open_over_game(slug),
            Mode::Launcher(_) => self.open_from_library(slug),
        }
    }

    /// Starts the game of `slug` from the library screen, or says why it does not.
    fn open_from_library(&mut self, slug: &str) {
        if self.modal_job_running() {
            self.say("Open the game again once the library has finished its work.");
            return;
        }
        self.refresh_games();
        let Some(scene) = self.scene() else {
            return;
        };
        match find(slug, scene.games()) {
            Ok(index) if scene.games()[index].is_installable => {
                let title = scene.games()[index].title.clone();
                self.say(format!("Tap {title} in the library to install it first."));
            }
            Ok(index) => self.start_game(index),
            Err(refusal) => self.say(refusal.message()),
        }
    }

    /// A shortcut was tapped while a game runs: the game stays unless the player says to leave.
    fn open_over_game(&mut self, slug: &str) {
        let Some((running, title)) = self.running_game.clone() else {
            return;
        };
        let Some(picker) = self.picker.clone() else {
            return;
        };
        if running == slug {
            // Already in front. A question about another game is taken back.
            if self.switch_to.take().is_some() {
                picker.dismiss_switch_question();
                self.audio.resume();
            }
            return;
        }
        if self.switch_to.as_deref() == Some(slug) {
            return;
        }
        let games = self
            .library
            .as_mut()
            .map_or_else(Vec::new, |library| library.scan());
        let next = match find(slug, &games) {
            Ok(index) => &games[index],
            Err(refusal) => {
                picker.show_toast(refusal.message());
                return;
            }
        };
        self.switch_to = Some(slug.to_owned());
        self.release_touches();
        self.audio.pause();
        picker.ask_switch_game(
            &format!(
                "{title} is running. Leave it and start {}? Progress since your last save will be lost.",
                next.title
            ),
            "Leave and start",
            "Keep playing",
        );
    }

    /// Puts a shortcut to game `index` of the library on the home screen, when the player
    /// agrees to the system's question.
    pub(super) fn add_home_shortcut(&mut self, index: usize) {
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let Some(scene) = self.scene() else {
            return;
        };
        let Some(game) = scene.games().get(index) else {
            return;
        };
        match find(&game.slug, scene.games()) {
            Ok(_) => {
                if !picker.pin_shortcut(&shortcut_of(game)) {
                    self.say("The home screen did not take the shortcut.");
                }
            }
            Err(Refusal::Shared) => self.say(
                "Several games have the same library name, so a shortcut could not tell them apart.",
            ),
            Err(refusal) => self.say(refusal.message()),
        }
    }

    /// Whether the sheet offers the shortcut, and gives the shortcuts on the home screen the
    /// titles and pictures the library has now.
    pub(super) fn sync_shortcuts(&mut self) {
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let can = self.library.is_some() && picker.can_pin_shortcuts();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.set_shortcuts_available(can);
        if !can {
            return;
        }
        for slug in picker.pinned_shortcuts() {
            if let Ok(index) = find(&slug, scene.games()) {
                picker.refresh_shortcut(&shortcut_of(&scene.games()[index]));
            }
        }
    }

    /// Turns off the shortcut of a game that left the library.
    pub(super) fn drop_shortcut(&mut self, slug: &str) {
        let gone = self
            .scene()
            .is_some_and(|scene| find(slug, scene.games()) == Err(Refusal::Missing));
        if gone && let Some(picker) = &self.picker {
            picker.disable_shortcut(slug, REMOVED);
        }
    }
}
