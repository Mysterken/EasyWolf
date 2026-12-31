//! Home screen shortcuts in the running app: making one from a game's sheet, opening the game
//! one asks for, and keeping those on the home screen in step with the library.

use super::*;
use crate::shortcuts::{Refusal, find, shortcut_of};
use wolf_text::tr;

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
        self.take_shortcut();
        if self.switch_to.is_some()
            && let Some(leave) = picker.take_switch_answer()
        {
            let next = self.switch_to.take();
            if leave {
                self.shortcut_wanted = next;
                self.show_library();
                self.veil_library(true);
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
        // The library comes back into sight when there is no start left to wait for: the icon
        // named no game, or the game did not start, and the library says why.
        if self.shortcut_wanted.is_none()
            && self.start_job.is_none()
            && self.own_saves_asked.is_none()
        {
            self.veil_library(false);
        }
    }

    /// Notes the game a home screen icon asked for, and hides the library before another frame
    /// of it is drawn. Called as soon as there is a system to ask, before the first frame.
    pub(super) fn take_shortcut(&mut self) {
        // A packaged game has no library, and no shortcuts.
        if self.library.is_none() {
            return;
        }
        if let Some(asked) = self
            .picker
            .as_ref()
            .and_then(|picker| picker.take_shortcut())
        {
            self.shortcut_wanted = Some(asked);
            self.veil_library(true);
        }
    }

    fn veil_library(&mut self, veiled: bool) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_veiled(veiled);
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
            self.say(tr::messages_open_the_game_again_once());
            return;
        }
        // A game the list has, and whose folder is still there, starts at once: reading all the
        // games first would only keep the player waiting.
        let listed = self.scene().is_some_and(|scene| {
            find(slug, scene.games()).is_ok_and(|index| {
                let game = &scene.games()[index];
                !game.is_installable && game.source_path.exists()
            })
        });
        if !listed {
            self.refresh_games();
        }
        let Some(scene) = self.scene() else {
            return;
        };
        match find(slug, scene.games()) {
            Ok(index) if scene.games()[index].is_installable => {
                let title = scene.games()[index].title.clone();
                self.say(tr::messages_tap_title_in_the_library(&title));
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
            &tr::messages_title_is_running_leave_it(&title, &next.title),
            tr::messages_leave_and_start(),
            tr::messages_keep_playing(),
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
                    self.say(tr::messages_the_home_screen_did_not());
                }
            }
            Err(Refusal::Shared) => self.say(tr::messages_several_games_have_the_same()),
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
            picker.disable_shortcut(slug, tr::messages_this_game_was_removed_from());
        }
    }
}
