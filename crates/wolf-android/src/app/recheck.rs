//! The list of games shown at once from what was remembered, and checked away from the app's
//! thread: what was added, removed or changed meanwhile arrives when the check is done.

use super::*;
use wolf_host::library::CheckState;

impl MobileApp {
    /// Lists the library for the screen that is back: read again when its folders changed,
    /// else checked.
    pub(super) fn list_after_return(&mut self) {
        if self.sync_shared_folder() {
            self.refresh_games();
        } else {
            self.recheck_games();
        }
        self.refresh_settings();
    }

    /// Shows the library again after time away: what is known at once (the games gone taken
    /// out, what was played), then what a check in the background finds. A library that
    /// cannot check in the background is listed again here.
    pub(super) fn recheck_games(&mut self) {
        let (Some(library), Mode::Launcher(scene)) = (&mut self.library, &self.mode) else {
            return;
        };
        if std::mem::take(&mut self.just_listed) {
            self.sync_after_list();
            return;
        }
        if self.check.is_none() {
            self.check = library.begin_check();
        }
        if self.check.is_none() {
            self.refresh_games();
            return;
        }
        let mut known = scene.shelved();
        library.update_known(&mut known);
        self.show_shelved(known);
        self.sync_after_list();
    }

    /// What follows a list that came from [`GameLibrary::remembered`] or a check: the marks
    /// and places the app keeps by game.
    pub(super) fn sync_after_list(&mut self) {
        self.sync_favorites();
        self.sync_available();
        self.sync_shortcuts();
        self.sync_location();
    }

    /// Tells the screen whether the library keeps patches and saves.
    pub(super) fn sync_available(&mut self) {
        let Some(library) = &self.library else {
            return;
        };
        let (patches, saves) = (library.patches().is_some(), library.saves().is_some());
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_patches_available(patches);
            scene.set_saves_available(saves);
        }
    }

    /// Lists `list` on the screen, unless it is what the screen lists already.
    fn show_shelved(&mut self, list: Shelved) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_shelved(list);
        }
    }

    /// Keeps the list now shown for the next time.
    pub(super) fn remember_games(&mut self) {
        if let (Some(library), Mode::Launcher(scene)) = (&mut self.library, &self.mode) {
            library.remember(&scene.shelved());
        }
    }

    /// Drops the check under way and what it found: it is older than what is on the screen.
    pub(super) fn forget_check(&mut self) {
        self.check = None;
        self.checked = None;
    }

    /// The app changed what a card counts (a save or a patch): the list is kept as shown, and a
    /// check that began before starts over.
    pub(super) fn counts_changed(&mut self) {
        let checking = self.check.is_some() || self.checked.is_some();
        self.forget_check();
        self.remember_games();
        if checking {
            self.check = self
                .library
                .as_mut()
                .and_then(|library| library.begin_check());
        }
    }

    /// Follows the check: its list is shown once nothing on the screen points at the one
    /// before (a finger, a sheet, a question, a job).
    pub(super) fn poll_check(&mut self) {
        if let Some(job) = &self.check {
            match job.poll() {
                CheckState::Running => {}
                CheckState::Lost => self.check = None,
                CheckState::Done(found) => {
                    self.check = None;
                    if let Some(library) = &mut self.library {
                        let list = library.finish_check(found);
                        library.remember(&list);
                        self.checked = Some(list);
                    }
                }
            }
        }
        if self.checked.is_none() || self.modal_job_running() || self.session.is_open() {
            return;
        }
        let Mode::Launcher(scene) = &self.mode else {
            return;
        };
        if scene.is_engaged() {
            return;
        }
        if let Some(list) = self.checked.take() {
            self.show_shelved(list);
            self.sync_after_list();
        }
    }
}
