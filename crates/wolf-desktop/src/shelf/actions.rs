//! What the shelf does with a game of its library: its details and icon, its star, its own
//! settings, and adding games through a file dialog or a drop.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use wolf_host::PlayerSettings;
use wolf_host::library::GameLibrary;
use wolf_host::settings::delete_override;
use wolf_host_ui::{ImportShown, SettingsContext};

use super::{Shelf, copy_into};
use crate::unpack;

/// The largest picture read for a game's icon.
const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;

/// What a file dialog is opened for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickKind {
    /// A game folder.
    GameFolder,
    /// A game in one file: an archive or a `Data.wolf`.
    GameFile,
    /// A picture for a game's icon.
    Image,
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
            PickKind::GameFolder => {
                Box::pin(dialog.set_title("Choose a game folder").pick_folder())
            }
            PickKind::GameFile => Box::pin(
                dialog
                    .set_title("Choose a game archive or Data.wolf")
                    .add_filter("Games", &["zip", "7z", "rar", "wolf"])
                    .add_filter("All files", &["*"])
                    .pick_file(),
            ),
            PickKind::Image => Box::pin(
                dialog
                    .set_title("Choose an icon")
                    .add_filter("Images", &["png", "jpg", "jpeg", "ico", "bmp"])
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
    /// What is still to be copied into the games folder, in the order it came.
    waiting: VecDeque<PathBuf>,
    /// The copy that runs: what it copies, and where its outcome arrives.
    adding: Option<(PathBuf, Receiver<Result<String, String>>)>,
}

impl Shelf {
    /// The shelf whose dialogs `picker` opens.
    #[must_use]
    pub fn with_picker(mut self, picker: FilePicker) -> Self {
        self.picker = picker;
        self
    }

    /// Opens a dialog for `kind`; while one is open, another is not.
    pub(super) fn pick(&mut self, kind: PickKind) {
        if self.work.picking.is_none() {
            self.work.picking = Some((kind, (self.picker)(kind)));
        }
    }

    /// Takes the answer of the dialog and of the copy that runs. True when the shelf changed.
    pub(super) fn poll_work(&mut self) -> bool {
        let picked = self.poll_pick();
        self.poll_add() || picked
    }

    fn poll_pick(&mut self) -> bool {
        let Some((kind, receiver)) = &self.work.picking else {
            return false;
        };
        let kind = *kind;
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
        }
        true
    }

    fn take_icon(&mut self, path: &Path) {
        let bytes = std::fs::metadata(path)
            .ok()
            .filter(|meta| meta.len() <= MAX_ICON_BYTES)
            .and_then(|_| std::fs::read(path).ok());
        if !bytes.is_some_and(|bytes| self.screen.set_details_icon(bytes)) {
            self.screen.set_message(
                Some("That file is not an image the library can show."),
                false,
            );
        }
    }

    /// Copies what the player dropped onto the window, or picked, into the games folder. The copy
    /// runs beside the window, one game after the other.
    pub fn add_dropped(&mut self, path: &Path) {
        if self.games_dir.is_none() {
            self.screen
                .set_message(Some("This library takes no new games."), false);
            return;
        }
        self.work.waiting.push_back(path.to_path_buf());
        self.start_next_add();
    }

    fn start_next_add(&mut self) {
        if self.work.adding.is_some() {
            return;
        }
        let (Some(dir), Some(source)) = (self.games_dir.clone(), self.work.waiting.pop_front())
        else {
            return;
        };
        let name = source
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        self.screen.set_import(Some(&ImportShown {
            title: format!("Adding {name}..."),
            fraction: 0.0,
            status: String::new(),
            indeterminate: true,
        }));
        self.screen.set_import_cancellable(false);
        let (sender, receiver) = channel();
        let from = source.clone();
        std::thread::spawn(move || {
            let _ = sender.send(copy_into(&dir, &from));
        });
        self.work.adding = Some((source, receiver));
    }

    fn poll_add(&mut self) -> bool {
        let Some((_, receiver)) = &self.work.adding else {
            return false;
        };
        let outcome = match receiver.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("The game could not be copied.".to_owned()),
        };
        self.finish_add(outcome);
        true
    }

    fn finish_add(&mut self, outcome: Result<String, String>) {
        self.work.adding = None;
        self.screen.set_import(None);
        match (outcome, self.games_dir.clone()) {
            (Ok(name), Some(dir)) => {
                self.refresh();
                self.screen
                    .set_message(Some(&format!("Added {name}.")), true);
                self.offer_dropped(&dir.join(&name));
            }
            (Err(error), _) => self.screen.set_message(Some(&error), false),
            (Ok(_), None) => {}
        }
        self.start_next_add();
    }

    /// Waits for the copies that are left, so that the window is not closed on half a game.
    pub(super) fn finish_work(&mut self) {
        while let Some((_, receiver)) = &self.work.adding {
            let outcome = receiver
                .recv()
                .unwrap_or_else(|_| Err("The game could not be copied.".to_owned()));
            self.finish_add(outcome);
        }
    }

    /// Whether a game is being copied in.
    #[cfg(test)]
    pub(super) fn is_adding(&self) -> bool {
        self.work.adding.is_some()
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
        let text = format!(
            "{} is on the shelf. Play it now, or build Windows, Linux, macOS, Android and Web versions of it.",
            self.games[at].title
        );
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
            Err(error) => self.screen.set_message(
                Some(&format!("The favorite could not be kept: {error}")),
                false,
            ),
        }
    }

    /// Opens the settings modal on the settings of game `at`, over the system ones.
    pub(super) fn open_game_settings(&mut self, at: usize) {
        let Some(game) = self.games.get(at) else {
            return;
        };
        let Some(file) = self.library.settings_file(game) else {
            self.screen
                .set_message(Some("Settings cannot be kept for this game."), false);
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
                    if let Err(error) = self
                        .session
                        .settings()
                        .save_override(&self.store.load(), &scope.file)
                    {
                        self.screen.set_message(
                            Some(&format!("The game's settings could not be saved: {error}")),
                            false,
                        );
                    }
                }
                None => self.store.save(self.session.settings()),
            }
        }
        if !self.session.is_open() && self.game_scope.take().is_some() {
            self.session.set_context(SettingsContext::System, false);
            self.session.adopt(self.store.load());
        }
    }
}
