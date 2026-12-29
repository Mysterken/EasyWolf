//! Opening a game's Saves Manager and putting an earlier copy of a save back.

use wolf_text::tr;
use super::*;
use wolf_host_ui::slint_launcher::restore_text;

impl MobileApp {
    /// Tells the screen whether the library keeps saves it can export and import, and how many
    /// each game has.
    pub(super) fn sync_saves(&mut self) {
        let store = self.library.as_ref().and_then(|library| library.saves());
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.set_saves_available(store.is_some());
        let counts = scene
            .games()
            .iter()
            .map(|game| {
                store.as_ref().map_or(0, |store| {
                    u32::try_from(store.summary(&game.slug).files).unwrap_or(u32::MAX)
                })
            })
            .collect();
        scene.set_save_counts(counts);
    }

    /// The store of saves and the game whose saves the screen shows; `None` when the library
    /// keeps none or another screen shows.
    pub(super) fn saves_target(&self) -> Option<(SaveStore, wolf_host::sideload::GameDescriptor)> {
        let Mode::Launcher(scene) = &self.mode else {
            return None;
        };
        let game = scene.games().get(scene.saves_game()?)?.clone();
        Some((self.library.as_ref()?.saves()?, game))
    }

    /// How far the device's local time is from UTC at `unix`, in seconds east.
    pub(super) fn utc_offset(&self, unix: i64) -> i32 {
        self.picker
            .as_ref()
            .map_or(0, |picker| picker.utc_offset_seconds(unix))
    }

    /// What the Saves screen of `slug` shows.
    pub(super) fn saves_view(&self, store: &SaveStore, slug: &str) -> SavesView {
        let offset = self.utc_offset(unix_now());
        SavesView {
            current: store.current_saves(slug),
            can_undo: store.has_backup(slug),
            copies: store
                .history(slug)
                .map_or_else(Vec::new, |history| history.copies()),
            utc_offset: offset,
            now: unix_now(),
        }
    }

    /// Shows the Saves screen of game `index` of the list.
    pub(super) fn open_saves(&mut self, index: usize) {
        let Some(store) = self.library.as_ref().and_then(|library| library.saves()) else {
            self.say(tr::messages_the_app_cannot_keep_saves());
            return;
        };
        let Mode::Launcher(scene) = &self.mode else {
            return;
        };
        let Some(game) = scene.games().get(index) else {
            return;
        };
        let view = self.saves_view(&store, &game.slug);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_saves(index, view);
        }
    }

    /// Shows the counts, the summary and the Undo row again, as the saves changed.
    pub(super) fn refresh_saves(&mut self) {
        self.sync_saves();
        self.counts_changed();
        if let Some((store, game)) = self.saves_target() {
            let view = self.saves_view(&store, &game.slug);
            if let Mode::Launcher(scene) = &mut self.mode {
                scene.set_saves_view(view);
            }
        }
    }

    /// Puts back earlier copy `at` of the list the screen shows.
    pub(super) fn restore_save_copy(&mut self, at: usize) {
        let target = self.saves_target();
        let Mode::Launcher(scene) = &self.mode else {
            return;
        };
        let view = scene.saves_view();
        let Some(((store, game), copy)) = target.zip(view.copies.get(at).cloned()) else {
            return;
        };
        let offset = view.utc_offset;
        let Some(history) = store.history(&game.slug) else {
            return;
        };
        let restored = history.at_utc_offset(offset).restore(&copy);
        self.refresh_saves();
        match restore_text(&copy, offset, restored) {
            Ok(text) => self.tell(text),
            Err(text) => self.say(text),
        }
    }
}
