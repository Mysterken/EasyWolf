//! What the shelf does with a game of its library: its details and icon, its star, its own
//! settings, and adding games through a file dialog or a drop.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use wolf_text::tr;

use wolf_host::PlayerSettings;
use wolf_host::library::GameLibrary;
use wolf_host::settings::delete_override;
use wolf_host_ui::SettingsContext;

use super::Shelf;
use crate::unpack;

/// The largest picture read for a game's icon.
const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;

/// What a file dialog is opened for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickKind {
    /// A game folder.
    GameFolder,
    /// A game in one file: an archive or a `Data.wolf`.
    GameFile,
    /// A picture for a game's icon.
    Image,
    /// A folder of saves to restore.
    SavesFolder,
    /// A `.zip` of saves to restore.
    SavesFile,
    /// Where to write an export of the saves, with the name proposed.
    SavesExport(String),
    /// A folder holding a patch.
    PatchFolder,
    /// A patch in one file.
    PatchFile,
}

/// Opens a file dialog and hands back where its answer arrives: the path picked, or `None` when
/// the player closed it. The dialog must not hold up the window.
pub type FilePicker = Box<dyn FnMut(PickKind) -> Receiver<Option<PathBuf>>>;

/// A picker that answers at once that nothing was picked: a shelf with no window has no dialog.
pub(super) fn no_picker() -> FilePicker {
    Box::new(|_| {
        let (sender, receiver) = channel();
        let _ = sender.send(None);
        receiver
    })
}

/// The file dialogs of the system, opened over `window`. Each waits on a thread of its own.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn system_picker(window: std::sync::Arc<winit::window::Window>) -> FilePicker {
    Box::new(move |kind| {
        let dialog = rfd::AsyncFileDialog::new().set_parent(&window);
        // The dialog is made here, on the window's thread, as macOS wants; its answer is
        // waited for elsewhere.
        let answer: std::pin::Pin<
            Box<dyn std::future::Future<Output = Option<rfd::FileHandle>> + Send>,
        > = match kind {
            PickKind::GameFolder => Box::pin(
                dialog
                    .set_title(tr::messages_choose_a_game_folder())
                    .pick_folder(),
            ),
            PickKind::GameFile => Box::pin(
                dialog
                    .set_title(tr::messages_choose_a_game_archive_or())
                    .add_filter(
                        tr::messages_games(),
                        &[
                            tr::messages_zip(),
                            "7z",
                            tr::messages_rar(),
                            tr::messages_wolf(),
                        ],
                    )
                    .add_filter(tr::messages_all_files(), &["*"])
                    .pick_file(),
            ),
            PickKind::Image => Box::pin(
                dialog
                    .set_title(tr::messages_choose_an_icon())
                    .add_filter(
                        tr::messages_images(),
                        &[
                            tr::messages_png(),
                            tr::messages_jpg(),
                            tr::messages_jpeg(),
                            tr::messages_ico(),
                            tr::messages_bmp(),
                        ],
                    )
                    .pick_file(),
            ),
            PickKind::SavesFolder => Box::pin(
                dialog
                    .set_title(tr::messages_choose_a_folder_of_saves())
                    .pick_folder(),
            ),
            PickKind::SavesFile => Box::pin(
                dialog
                    .set_title(tr::messages_choose_a_zip_of_saves())
                    .add_filter(tr::messages_zip_archives(), &[tr::messages_zip()])
                    .pick_file(),
            ),
            PickKind::SavesExport(name) => Box::pin(
                dialog
                    .set_title(tr::messages_export_saves())
                    .set_file_name(name)
                    .add_filter(tr::messages_zip_archives(), &[tr::messages_zip()])
                    .save_file(),
            ),
            PickKind::PatchFolder => Box::pin(
                dialog
                    .set_title(tr::messages_choose_a_patch_folder())
                    .pick_folder(),
            ),
            PickKind::PatchFile => Box::pin(
                dialog
                    .set_title(tr::messages_choose_a_patch_file())
                    .pick_file(),
            ),
        };
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            let picked = pollster::block_on(answer).map(|file| file.path().to_path_buf());
            let _ = sender.send(picked);
        });
        receiver
    })
}

/// The game whose own settings the modal shows.
pub(super) struct GameScope {
    file: PathBuf,
}

/// The work of a shelf that runs beside the window.
#[derive(Default)]
pub(super) struct Work {
    /// The dialog that is open.
    picking: Option<(PickKind, Receiver<Option<PathBuf>>)>,
    /// The saves and patches being read or copied.
    pub(super) managing: super::managers::Managing,
}

#[cfg(test)]
impl Work {
    /// Whether no dialog is open and nothing is being read or copied.
    pub(super) fn is_idle(&self) -> bool {
        self.picking.is_none() && self.managing.is_idle()
    }
}

impl Shelf {
    /// Opens a dialog for `kind`; while one is open, another is not.
    pub(super) fn pick(&mut self, kind: PickKind) {
        if self.work.picking.is_none() {
            let answer = (self.picker)(kind.clone());
            self.work.picking = Some((kind, answer));
        }
    }

    /// Takes the answer of the dialog. True when the shelf changed.
    pub(super) fn poll_work(&mut self) -> bool {
        let picked = self.poll_pick();
        let managed = self.poll_managing();
        picked || managed
    }

    fn poll_pick(&mut self) -> bool {
        let Some((kind, receiver)) = &self.work.picking else {
            return false;
        };
        let kind = kind.clone();
        let answer = match receiver.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => None,
        };
        self.work.picking = None;
        let Some(path) = answer else {
            return true;
        };
        match kind {
            PickKind::GameFolder | PickKind::GameFile => self.add_dropped(&path),
            PickKind::Image => self.take_icon(&path),
            PickKind::SavesFolder => self.read_saves_pick(&path, true),
            PickKind::SavesFile => self.read_saves_pick(&path, false),
            PickKind::SavesExport(_) => self.export_saves_to(&path),
            PickKind::PatchFolder => self.add_patch(&path, true),
            PickKind::PatchFile => self.add_patch(&path, false),
        }
        true
    }

    fn take_icon(&mut self, path: &Path) {
        let bytes = std::fs::metadata(path)
            .ok()
            .filter(|meta| meta.len() <= MAX_ICON_BYTES)
            .and_then(|_| std::fs::read(path).ok());
        if !bytes.is_some_and(|bytes| self.screen.set_details_icon(bytes)) {
            self.screen
                .set_message(Some(tr::messages_that_file_is_not_an()), false);
        }
    }

    /// Adds what the player dropped onto the window, or picked, to the library where it is:
    /// nothing is copied.
    pub fn add_dropped(&mut self, path: &Path) {
        match self.library.link_game(path) {
            Ok(added) => {
                self.refresh();
                let name = added
                    .file_name()
                    .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
                self.screen
                    .set_message(Some(&tr::messages_added_name(&name)), true);
                self.offer_dropped(&added);
            }
            Err(error) => self.screen.set_message(Some(&error), false),
        }
    }

    /// A game folder, or a `.zip`, `.7z` or `.rar` archive, was added: offers to play it or to
    /// package it. Other single files are only added.
    pub(super) fn offer_dropped(&mut self, added: &Path) {
        let archive = unpack::is_archive(added);
        if !added.is_dir() && !archive {
            return;
        }
        // The games of a dropped folder are folders; a dropped archive is itself the game.
        let Some(at) = self.games.iter().position(|game| {
            (archive || (!game.is_archive && !game.is_installable))
                && game.source_path.starts_with(added)
        }) else {
            return;
        };
        let text = tr::messages_title_is_on_the_shelf(&self.games[at].title);
        self.screen.show_drop_offer(at, &text);
    }

    /// Keeps what the details sheet holds for game `at`, and lists the games again.
    pub(super) fn save_details(&mut self, at: usize) {
        let Some(game) = self.games.get(at).cloned() else {
            return;
        };
        let form = self.screen.details_form();
        let saved = self.library.save_details(&game, &form);
        self.refresh();
        if let Err(error) = saved {
            self.screen.set_message(Some(&error), false);
        }
    }

    /// A game given a name of its own keeps the star of the one it shared. The library is told
    /// once the stars are stored.
    pub(super) fn carry_split_favorites(&mut self, kept: &mut PlayerSettings) {
        let splits = self.library.split_games();
        let mut starred = false;
        for (shared, own) in &splits {
            starred |= kept.is_favorite(shared) && kept.set_favorite(own, true);
        }
        if starred {
            if let Err(error) = kept.save(self.store.path()) {
                log::warn!("The favorites could not be kept: {error}");
                return;
            }
            self.session.adopt(kept.clone());
        }
        if !splits.is_empty() {
            self.library.split_games_carried(&splits);
        }
    }

    /// Stars or unstars game `at`, among the settings of the player.
    pub(super) fn toggle_favorite(&mut self, at: usize) {
        let Some(slug) = self.games.get(at).map(|game| game.slug.clone()) else {
            return;
        };
        let mut settings = self.store.load();
        let starred = !settings.is_favorite(&slug);
        settings.set_favorite(&slug, starred);
        match settings.save(self.store.path()) {
            Ok(()) => {
                self.session.adopt(settings);
                self.refresh();
            }
            Err(error) => self
                .screen
                .set_message(Some(&tr::messages_the_favorite_could_not_be(&error)), false),
        }
    }

    /// Opens the settings modal on the settings of game `at`, over the system ones.
    pub(super) fn open_game_settings(&mut self, at: usize) {
        let Some(game) = self.games.get(at) else {
            return;
        };
        let Some(file) = self.library.settings_file(game) else {
            self.screen
                .set_message(Some(tr::messages_settings_cannot_be_kept_for()), false);
            return;
        };
        if self.session.is_open() {
            return;
        }
        let context = SettingsContext::Game {
            title: game.title.clone(),
            game_id: game.slug.clone(),
        };
        let effective = PlayerSettings::load_override(&self.store.load(), &file);
        self.game_scope = Some(GameScope { file });
        self.screen.set_message(None, false);
        self.session.set_context(context, false);
        self.session.adopt(effective);
        self.session.open();
    }

    /// Writes the edit the modal holds: a game's settings go to the game's file, as what differs
    /// from the system ones; the system's go to theirs.
    pub(super) fn keep_settings(&mut self, held: bool) {
        if self.session.take_reset_to_defaults()
            && let Some(scope) = &self.game_scope
        {
            if let Err(error) = delete_override(&scope.file) {
                log::warn!("the game's settings could not be reset: {error}");
            }
            self.session.apply_defaults(self.store.load());
        }
        if self.session.take_save(held) {
            match &self.game_scope {
                Some(scope) => {
                    let edited = self.session.settings();
                    if let Some(system) = self.store.load().taking_menu_language(edited) {
                        self.store.save(&system);
                    }
                    if let Err(error) = self
                        .session
                        .settings()
                        .save_override(&self.store.load(), &scope.file)
                    {
                        self.screen.set_message(
                            Some(&tr::messages_the_game_s_settings_could(&error)),
                            false,
                        );
                    }
                }
                None => self.store_settings(),
            }
        }
        if !self.session.is_open() && self.game_scope.take().is_some() {
            self.session.set_context(SettingsContext::System, false);
            self.session.adopt(self.store.load());
        }
    }
}
