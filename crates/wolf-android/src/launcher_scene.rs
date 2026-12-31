//! The game library screen. What the player sees and touches is the Slint launcher of
//! `wolf_host_ui::SlintLauncher` (`ui/launcher/window.slint`): a grid of game cards, an action sheet per game
//! (play, saves, patches, remove), the Add game sheet and the import's progress. This module holds
//! the library's side of it: the games, what the library keeps (saves, patches), the last message,
//! and the events the player's choices come out as ([`LauncherEvent`]) for the app to carry out.
//!
//! The gear opens the app's settings modal ([`LauncherEvent::OpenSettings`]); what the app offers
//! beyond it (the SoundFont file, the shared folder) is a list of library options
//! ([`LauncherScene::set_options`]), each answering with one event.
//!
//! The older screen of this module drew itself into the frame pixel by pixel; the Slint launcher
//! replaced it, and the scene only asks it for the frame ([`LauncherScene::draw`]).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use wolf_host::save_history::{CurrentSave, KeptSave};
use wolf_host_ui::slint_launcher::saves_shown;
use wolf_text::tr;

use winit::event::TouchPhase;
use wolf_host::ThemeMode;
use wolf_host::import::Progress;
use wolf_host::importer::{DuplicateKind, DuplicateMatch};
use wolf_host::library::{CardCounts, Shelved};
use wolf_host::sideload::GameDescriptor;
use wolf_host_ui::slint_launcher::{DetailsForm, ImportShown, PatchData};
use wolf_host_ui::{InputHintMode, LauncherSpot, LauncherUiEvent, PointerPhase, SlintLauncher};

/// What the player chose on the screen, for the app to carry out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherEvent {
    /// Start game `n` of the list.
    Launch(usize),
    /// Open the system's picker on a game folder.
    PickFolder,
    /// Open it on a `.zip` or `Data.wolf`.
    PickFile,
    /// Stop the import that is running.
    CancelImport,
    /// "View" on the line about a newer version.
    ViewUpdate,
    /// "Dismiss" on that line.
    DismissUpdate,
    /// Remove game `n` of the list (confirmed).
    Remove(usize),
    /// "Install Game" of the `.7z` / `.rar` card `n` of the list: unpack it into the library.
    InstallGame(usize),
    /// "Extract Game" of the `.zip` card `n` of the list: unpack it in place, into a folder that
    /// keeps the game's name (and so its saves and patches).
    ExtractGame(usize),
    /// The player backed out of the question about a game that is in the library already
    /// ([`LauncherScene::ask_duplicate`]): nothing is added.
    DuplicateCancel,
    /// The player chose to keep both games ("Import Copy Anyway", "Install Separately").
    DuplicateKeepBoth,
    /// The player chose to replace the game of the library with the one being added.
    DuplicateReplace,
    /// The player kept the archive that was unpacked ([`LauncherScene::ask_delete_archive`]).
    KeepArchive,
    /// The player chose to delete the archive that was unpacked.
    DeleteArchive,
    /// The gear was tapped: open the settings modal.
    OpenSettings,
    /// Open the system's page where the player allows All files access (the shared folder).
    AllowSharedFolder,
    /// The player answered "Not now" to the question about the shared folder.
    SkipSharedFolder,
    /// Open the picker on a SoundFont file.
    ChooseSoundFont,
    /// Go back to the SoundFont the app carries.
    UseBuiltinSoundFont,
    /// "Game Settings" of game `n` of the list: open the settings modal on its overrides.
    OpenGameSettings(usize),
    /// "Patch Manager" of game `n` of the list: show its patches
    /// ([`LauncherScene::show_patches`]).
    OpenPatches(usize),
    /// Open the picker on a patch folder.
    AddPatchFolder,
    /// Open it on a patch `.zip`.
    AddPatchFile,
    /// Turn patch `n` of the sheet on or off.
    TogglePatch(usize),
    /// Move patch `n` of the sheet one place up (it wins more).
    MovePatchUp(usize),
    /// Move patch `n` of the sheet one place down.
    MovePatchDown(usize),
    /// Remove patch `n` of the sheet (confirmed).
    RemovePatch(usize),
    /// Turn every patch of the game off.
    ResetPatches,
    /// "Saves Manager" of game `n` of the list: show its saves ([`LauncherScene::show_saves`]).
    OpenSaves(usize),
    /// Write the game's saves to a place the player chooses.
    ExportSaves,
    /// Open the picker on a folder of saves.
    ImportSavesFolder,
    /// Open it on a `.zip` of saves.
    ImportSavesFile,
    /// The player confirmed replacing the saves with the pick ([`LauncherScene::ask_import_saves`]).
    ConfirmSavesImport,
    /// The player backed out of that question: nothing is replaced.
    DeclineSavesImport,
    /// Put the saves back as they were before the last import.
    UndoSaves,
    /// Put back earlier copy `n` of [`SavesView::copies`] (confirmed).
    RestoreSaveCopy(usize),
    /// Put a shortcut to this game on the home screen.
    AddHomeShortcut(usize),
    /// Open the folder picker for the folder the games are kept in.
    ChangeSharedFolder,
    /// Keep the games in the default folder again.
    UseDefaultGamesFolder,
    /// Star or unstar game `n` of the list.
    ToggleFavorite(usize),
    /// Open the picker on an image for the icon of the details sheet.
    ChangeIcon,
    /// "Save Changes" of the details sheet of game `n` of the list: the form is
    /// [`LauncherScene::details_form`].
    SaveDetails(usize),
    /// The details sheet of game `n` of the list came up: the app may tell what controls the
    /// game reads ([`LauncherScene::set_controls`]).
    OpenDetails(usize),
}

/// One answer a setting's row offers, and what it asks of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowChoice {
    /// The text shown for the answer.
    pub label: &'static str,
    /// What choosing the answer asks of the launcher.
    pub event: LauncherEvent,
    /// A line of its own under the option in the library options sheet. `None` takes the row's
    /// "`<label>: <value>`" line.
    pub detail: Option<&'static str>,
}

/// A setting the app keeps outside the settings modal: its name, its value now and the choices a
/// tap on it offers. A row with no choice shows a value that cannot be changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsRow {
    /// The row's name.
    pub label: &'static str,
    /// The row's current value, as text.
    pub value: String,
    /// The answers the row offers.
    pub choices: Vec<RowChoice>,
    /// What a tap on the row asks of the app at once, with no choice to make: a setting that is
    /// changed somewhere else, in the system's settings.
    pub tap: Option<LauncherEvent>,
}

/// One thing the library options sheet offers, and what choosing it asks of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionRow {
    /// The row's name.
    pub label: String,
    /// A line under it: the setting it belongs to and its value now.
    pub detail: String,
    /// What tapping the row asks of the launcher.
    pub event: LauncherEvent,
}

impl OptionRow {
    /// The options of `rows`: a row that asks at once is one option, a row with choices one per
    /// choice, each naming the row and its value.
    pub fn from_rows(rows: &[SettingsRow]) -> Vec<Self> {
        let mut options = Vec::new();
        for row in rows {
            let detail = format!("{}: {}", row.label, row.value);
            if let Some(event) = row.tap {
                options.push(Self {
                    label: row.label.to_owned(),
                    detail: row.value.clone(),
                    event,
                });
            }
            options.extend(row.choices.iter().map(|choice| Self {
                label: choice.label.to_owned(),
                detail: choice.detail.map_or_else(|| detail.clone(), str::to_owned),
                event: choice.event,
            }));
        }
        options
    }
}

/// A patch of the game shown on the patches sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchRow {
    /// The patch's name.
    pub name: String,
    /// Whether the patch is applied.
    pub enabled: bool,
}

/// What the saves sheet says of the game's saves.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SavesView {
    /// The save files the game has now.
    pub current: Vec<CurrentSave>,
    /// There is an import to undo.
    pub can_undo: bool,
    /// The earlier copies of the saves, the newest first.
    pub copies: Vec<KeptSave>,
    /// The offset from UTC their dates are shown in, in seconds east.
    pub utc_offset: i32,
    /// The time the dates are worded from, in Unix seconds.
    pub now: i64,
}

/// The library screen for a list of games.
pub struct LauncherScene {
    games: Vec<GameDescriptor>,
    screen: SlintLauncher,
    /// Whether the library keeps patches: the action sheet offers the Patch Manager.
    patches_available: bool,
    /// Whether the library keeps saves: the action sheet offers the Saves Manager.
    saves_available: bool,
    /// Per game, how many patches are on and how many saves there are (the cards say so).
    patch_counts: Vec<u32>,
    save_counts: Vec<u32>,
    patch_rows: Vec<PatchRow>,
    saves_view: SavesView,
    options: Vec<OptionRow>,
    /// Where the games are kept, in words, while that is the shared folder; `None` for the app's
    /// own folder.
    home: Option<String>,
    /// The shared folder holding games, while it is in use: a game in it is the player's own
    /// folder, and removing it says so.
    shared_games_dir: Option<std::path::PathBuf>,
    /// The finger that is down.
    finger: Option<u64>,
    /// Whether a sheet or a question was already up when that finger landed.
    pressed_on_dialog: bool,
    /// A line shown at the bottom: why the last game did not start, or that one was added.
    message: Option<String>,
    /// The message is good news, not an error.
    notice: bool,
    import: Option<ImportShown>,
    events: VecDeque<LauncherEvent>,
    dirty: bool,
}

impl LauncherScene {
    /// The screen listing `games` in a `width` x `height` window.
    pub fn new(games: Vec<GameDescriptor>, width: u32, height: u32) -> Self {
        let mut scene = Self {
            games: Vec::new(),
            screen: SlintLauncher::new(),
            patches_available: false,
            saves_available: false,
            patch_counts: Vec::new(),
            save_counts: Vec::new(),
            patch_rows: Vec::new(),
            saves_view: SavesView::default(),
            options: Vec::new(),
            home: None,
            shared_games_dir: None,
            finger: None,
            pressed_on_dialog: false,
            message: None,
            notice: false,
            import: None,
            events: VecDeque::new(),
            dirty: true,
        };
        // A `.zip` game is unpacked in place by the app (`MobileApp::extract_game`).
        scene.screen.set_extract_available(true);
        scene.set_games(games);
        if width > 0 && height > 0 {
            scene.screen.resize(width, height);
        }
        scene
    }

    /// Draws the screen's text that Slint cannot (the titles of Japanese games) with `font`, a
    /// face of the device; `None` is the 8x8 bitmap font.
    pub fn set_font(&mut self, font: Option<Arc<wolf_render::FontFace>>) {
        self.screen.set_font(font);
        self.dirty = true;
    }

    /// The player's theme, and whether the system asks for the light one (for the theme "System").
    pub fn set_theme(&mut self, mode: ThemeMode, system_light: Option<bool>) {
        self.screen.set_theme(mode);
        self.screen.set_system_light(system_light);
    }

    /// A turn of the mouse wheel over window pixel `(x, y)`, by `delta_x` and `delta_y` pixels:
    /// the list under it scrolls. True when something took it.
    pub fn scroll(&mut self, x: i32, y: i32, delta_x: f32, delta_y: f32) -> bool {
        let took = self.screen.scroll(x, y, delta_x, delta_y);
        if took {
            self.dirty = true;
        }
        took
    }

    /// The player's interface size, which the screen's scale follows.
    pub fn set_ui_scale(&mut self, ui_scale: f32) {
        self.screen.set_ui_scale(ui_scale);
    }

    /// Lists `games` instead, as the library changed.
    pub fn set_games(&mut self, games: Vec<GameDescriptor>) {
        self.games = games;
        let count = self.games.len();
        self.patch_counts.resize(count, 0);
        self.save_counts.resize(count, 0);
        self.release();
        self.push_games();
    }

    fn push_games(&mut self) {
        let notes = self
            .games
            .iter()
            .map(|game| self.remove_note(Some(game)))
            .collect();
        self.screen.set_games(&self.games, notes);
        self.screen
            .set_counts(&self.save_counts, &self.patch_counts);
        self.dirty = true;
    }

    /// Marks the game `slug` as new (or not) on its card, without listing the library again.
    pub fn set_game_new(&mut self, slug: &str, is_new: bool) {
        if let Some(game) = self.games.iter_mut().find(|game| game.slug == slug)
            && game.is_new != is_new
        {
            game.is_new = is_new;
            self.push_games();
        }
    }

    /// The list on the screen with what each card counts.
    pub fn shelved(&self) -> Shelved {
        let counts = (0..self.games.len())
            .map(|at| CardCounts {
                saves: self.save_counts.get(at).copied().unwrap_or(0),
                patches: self.patch_counts.get(at).copied().unwrap_or(0),
            })
            .collect();
        Shelved {
            games: self.games.clone(),
            counts,
        }
    }

    /// Lists `list` instead, unless it is what the screen lists already (the marks of the
    /// favorites aside, which are not part of it). The focus stays on its game and the screen
    /// where it was scrolled to.
    pub fn show_shelved(&mut self, mut list: Shelved) {
        for game in &mut list.games {
            game.is_favorite = self
                .games
                .iter()
                .any(|shown| shown.is_favorite && shown.slug == game.slug);
        }
        if self.shelved() == list {
            return;
        }
        let focused = self
            .screen
            .selected_game()
            .and_then(|at| self.games.get(at))
            .map(|game| game.source_path.clone());
        self.games = list.games;
        self.save_counts = list.counts.iter().map(|counts| counts.saves).collect();
        self.patch_counts = list.counts.iter().map(|counts| counts.patches).collect();
        self.push_games();
        if let Some(at) =
            focused.and_then(|path| self.games.iter().position(|game| game.source_path == path))
        {
            self.screen.keep_focus_on(at);
        }
    }

    /// The place in the list of the game whose card has the focus.
    #[cfg(test)]
    pub fn focused_game(&self) -> Option<usize> {
        self.screen.selected_game()
    }

    /// Whether a finger is down or a sheet or question is up: what is on the screen points at
    /// the list as it is.
    pub fn is_engaged(&self) -> bool {
        self.finger.is_some() || self.screen.has_dialog()
    }

    /// Returns the games listed in the library.
    pub fn games(&self) -> &[GameDescriptor] {
        &self.games
    }

    /// Says where the games are kept while that is the shared folder (`None` for the app's own
    /// folder, which the screen does not mention): the empty library and the Add game sheet say it.
    pub fn set_home(&mut self, home: Option<String>) {
        if self.home != home {
            self.screen.set_home(home.as_deref());
            self.home = home;
            self.dirty = true;
        }
    }

    /// Says which folder is the shared one holding games (`None` when none is in use): removing a
    /// game inside it names the path and says the folder is deleted from shared storage.
    pub fn set_shared_games_dir(&mut self, dir: Option<std::path::PathBuf>) {
        if self.shared_games_dir != dir {
            self.shared_games_dir = dir;
            self.push_games();
        }
    }

    /// Asks whether to delete `archive`, the file the game `title` was just unpacked from: the
    /// answer comes as [`LauncherEvent::DeleteArchive`] or [`LauncherEvent::KeepArchive`].
    pub fn ask_delete_archive(&mut self, title: &str, archive: &std::path::Path) {
        let shown = archive.file_name().map_or_else(
            || archive.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        self.screen.ask_delete_archive(title, &shown);
        self.dirty = true;
    }

    /// Asks whether to delete `archive`, the `.zip` the game `title` was just unpacked from in
    /// place ("Game Extracted!"): the answer comes as [`LauncherEvent::DeleteArchive`] or
    /// [`LauncherEvent::KeepArchive`].
    pub fn ask_delete_zip(&mut self, title: &str, archive: &std::path::Path) {
        let shown = archive.file_name().map_or_else(
            || archive.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        self.screen.ask_delete_zip(title, &shown);
        self.dirty = true;
    }

    /// Asks what to do with the game being added, which `found` says is in the library already: the
    /// answer comes as [`LauncherEvent::DuplicateCancel`], [`LauncherEvent::DuplicateKeepBoth`] or
    /// [`LauncherEvent::DuplicateReplace`].
    pub fn ask_duplicate(&mut self, found: &DuplicateMatch) {
        let exact = found.kind == DuplicateKind::Exact;
        let sentence = if exact {
            tr::messages_this_exact_game_is_already(&found.existing_title, found.existing_label)
        } else {
            if found.existing_label == "ZIP" {
                tr::messages_in_library_as_zip(&found.existing_title, &found.existing_slug)
            } else {
                tr::messages_in_library_as_folder(&found.existing_title, &found.existing_slug)
            }
        };
        let message = format!(
            "{} {sentence}",
            tr::messages_adding_title(&found.incoming_title)
        );
        self.screen
            .ask_duplicate(&message, exact, found.can_replace && !exact);
        self.dirty = true;
    }

    /// Asks once whether the games may be kept in `games_dir` (the shared folder): the answer
    /// comes as [`LauncherEvent::AllowSharedFolder`] or [`LauncherEvent::SkipSharedFolder`].
    /// Nothing is asked over another sheet.
    pub fn ask_shared_folder(&mut self, games_dir: &std::path::Path) {
        self.screen
            .ask_shared_folder(&games_dir.display().to_string());
        self.dirty = true;
    }

    /// The note of the confirmation to remove `game`: the folder is the player's own when it lies
    /// in the shared folder.
    fn remove_note(&self, game: Option<&GameDescriptor>) -> String {
        match (game, &self.shared_games_dir) {
            (Some(game), Some(shared)) if game.source_path.starts_with(shared) => {
                let path = game.source_path.display();
                if game.is_archive {
                    tr::messages_delete_shared_file(path)
                } else {
                    tr::messages_delete_shared_folder(path)
                }
            }
            _ => tr::messages_this_deletes_the_game_s().to_owned(),
        }
    }

    /// The things the library options sheet offers, as the settings are now; none hides its button.
    pub fn set_options(&mut self, options: Vec<OptionRow>) {
        let shown: Vec<(String, String)> = options
            .iter()
            .map(|option| (option.label.clone(), option.detail.clone()))
            .collect();
        self.screen.set_options(&shown);
        self.options = options;
        self.dirty = true;
    }

    /// Returns the rows of the library options sheet.
    pub fn options(&self) -> &[OptionRow] {
        &self.options
    }

    /// Says whether the library keeps patches: when it does, the action sheet offers the Patch
    /// Manager. Off for a library that keeps none, which then shows nothing about patches.
    pub fn set_patches_available(&mut self, available: bool) {
        self.patches_available = available;
        self.screen.set_patches_available(available);
        self.dirty = true;
    }

    /// Whether the action sheet offers the Patch Manager.
    pub fn patches_available(&self) -> bool {
        self.patches_available
    }

    /// Sets how many patches are on for each game (one count per game of the list): the cards
    /// say so.
    pub fn set_patch_counts(&mut self, counts: Vec<u32>) {
        self.patch_counts = counts;
        self.patch_counts.resize(self.games.len(), 0);
        self.screen
            .set_counts(&self.save_counts, &self.patch_counts);
        self.dirty = true;
    }

    /// Shows the patches of game `game` of the list, `rows` in the order they are laid (the top
    /// one first), on the patches sheet.
    pub fn show_patches(&mut self, game: usize, rows: Vec<PatchRow>) {
        self.patch_rows = rows;
        self.screen.show_patches(game, &self.patch_data());
        self.drop_covered_finger();
        self.dirty = true;
    }

    /// Replaces the patch rows, as one changed. A question about a row that is gone closes.
    pub fn set_patch_rows(&mut self, rows: Vec<PatchRow>) {
        self.patch_rows = rows;
        self.screen.set_patches(&self.patch_data());
        self.dirty = true;
    }

    fn patch_data(&self) -> Vec<PatchData> {
        self.patch_rows
            .iter()
            .map(|row| PatchData {
                name: row.name.clone(),
                enabled: row.enabled,
            })
            .collect()
    }

    /// Returns the rows of the patch list.
    pub fn patch_rows(&self) -> &[PatchRow] {
        &self.patch_rows
    }

    /// Whether the patches sheet is up.
    pub fn is_patches_open(&self) -> bool {
        self.screen.patches_game().is_some()
    }

    /// The game whose patches the sheet shows, as an index of the list; `None` while it is closed.
    pub fn patches_game(&self) -> Option<usize> {
        self.screen.patches_game()
    }

    /// Says whether the library keeps saves: when it does, the action sheet offers the Saves
    /// Manager. Off for a library that keeps none, which then shows nothing about saves.
    pub fn set_saves_available(&mut self, available: bool) {
        self.saves_available = available;
        self.screen.set_saves_available(available);
        self.dirty = true;
    }

    /// Whether the action sheet offers the Saves Manager.
    pub fn saves_available(&self) -> bool {
        self.saves_available
    }

    /// Sets how many saves each game has (one count per game of the list): the cards say so.
    pub fn set_save_counts(&mut self, counts: Vec<u32>) {
        self.save_counts = counts;
        self.save_counts.resize(self.games.len(), 0);
        self.screen
            .set_counts(&self.save_counts, &self.patch_counts);
        self.dirty = true;
    }

    /// How many saves each card says its game has, in the order of the list.
    #[cfg(test)]
    pub(crate) fn save_counts(&self) -> &[u32] {
        &self.save_counts
    }

    /// Shows the saves sheet of game `game` of the list.
    pub fn show_saves(&mut self, game: usize, view: SavesView) {
        self.screen.show_saves(game, view.can_undo);
        self.drop_covered_finger();
        self.list_saves(view);
        self.dirty = true;
    }

    /// Says whether the game sheet offers a home screen shortcut.
    pub fn set_shortcuts_available(&mut self, available: bool) {
        self.screen.set_home_shortcuts_available(available);
        self.dirty = true;
    }

    /// Replaces what the saves sheet says, as the saves changed.
    pub fn set_saves_view(&mut self, view: SavesView) {
        self.screen.update_saves(view.can_undo);
        self.list_saves(view);
    }

    fn list_saves(&mut self, view: SavesView) {
        self.screen.set_saves(&saves_shown(
            &view.current,
            &view.copies,
            view.utc_offset,
            view.now,
        ));
        self.saves_view = view;
        self.dirty = true;
    }

    /// Words again what was worded when it was shown, the language having changed: the games'
    /// notes and the save rows of the open sheet.
    pub(crate) fn reword(&mut self) {
        self.push_games();
        if self.is_saves_open() {
            self.list_saves(self.saves_view.clone());
        }
    }

    /// The name and the date of each row the sheet lists.
    #[cfg(test)]
    pub(crate) fn save_rows_text(&self) -> Vec<(String, String)> {
        let rows = self.screen.saves().rows.iter();
        rows.map(|row| (row.name.clone(), row.when.clone()))
            .collect()
    }

    /// Returns the saves view of the open game.
    pub fn saves_view(&self) -> &SavesView {
        &self.saves_view
    }

    /// Whether the saves sheet is up.
    pub fn is_saves_open(&self) -> bool {
        self.screen.saves_game().is_some()
    }

    /// The game whose saves the sheet shows, as an index of the list; `None` while it is closed.
    pub fn saves_game(&self) -> Option<usize> {
        self.screen.saves_game()
    }

    /// Asks whether to replace the game's saves with the `files` files of the pick called `name`.
    /// The answer comes as [`LauncherEvent::ConfirmSavesImport`] or
    /// [`LauncherEvent::DeclineSavesImport`]; any way of closing the question is a decline.
    pub fn ask_import_saves(&mut self, files: usize, name: &str) {
        self.set_message(None);
        self.screen.ask_import_saves(files, name);
        self.dirty = true;
    }

    /// Asks whether to import the `files` saves a game came with; answered as
    /// [`Self::ask_import_saves`] is.
    pub fn ask_own_saves(&mut self, files: usize) {
        self.set_message(None);
        self.screen.ask_own_saves(files);
        self.dirty = true;
    }

    /// Hides all of the library: a home screen icon asked for a game, and nothing of the
    /// library is to be seen on the way to it.
    pub fn set_veiled(&mut self, veiled: bool) {
        if veiled != self.screen.is_veiled() {
            self.screen.set_veiled(veiled);
            self.dirty = true;
        }
    }

    /// Whether the library is hidden ([`Self::set_veiled`]).
    pub fn is_veiled(&self) -> bool {
        self.screen.is_veiled()
    }

    /// The line shown at the bottom, if any.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    /// Shows `message` at the bottom as an error, or clears it.
    pub fn set_message(&mut self, message: Option<String>) {
        self.message = message;
        self.notice = false;
        self.screen.set_message(self.message.as_deref(), false);
        self.dirty = true;
    }

    /// Shows `message` at the bottom as good news.
    pub fn set_notice(&mut self, message: String) {
        self.screen.set_message(Some(&message), true);
        self.message = Some(message);
        self.notice = true;
        self.dirty = true;
    }

    /// Whether the message is good news, not an error.
    pub fn is_notice(&self) -> bool {
        self.notice
    }

    /// What the player's moves on the screen asked to be heard and felt since the last call
    /// ([`SlintLauncher::take_ui_cues`]). The screen's events are pulled first, which
    /// is where its launches and switches are told.
    pub fn take_ui_cues(&mut self) -> Vec<wolf_host::ui_feedback::UiCue> {
        self.pull_events();
        self.screen.take_ui_cues()
    }

    /// What the player chose since the last call, oldest first.
    pub fn take_event(&mut self) -> Option<LauncherEvent> {
        self.pull_events();
        self.events.pop_front()
    }

    /// Takes what the screen reports and turns it into events of the app.
    // lint-complexity: allow(reason = "flat table: one arm per launcher event")
    fn pull_events(&mut self) {
        for event in self.screen.take_events() {
            let mapped = match event {
                LauncherUiEvent::Launch(at) => LauncherEvent::Launch(at),
                LauncherUiEvent::OpenSettings => LauncherEvent::OpenSettings,
                LauncherUiEvent::AddGameFolder => LauncherEvent::PickFolder,
                LauncherUiEvent::AddGameFile => LauncherEvent::PickFile,
                LauncherUiEvent::CancelImport => LauncherEvent::CancelImport,
                LauncherUiEvent::ViewUpdate => LauncherEvent::ViewUpdate,
                LauncherUiEvent::DismissUpdate => LauncherEvent::DismissUpdate,
                LauncherUiEvent::Remove(at) => LauncherEvent::Remove(at),
                LauncherUiEvent::InstallGame(at) => LauncherEvent::InstallGame(at),
                LauncherUiEvent::ExtractGame(at) => LauncherEvent::ExtractGame(at),
                LauncherUiEvent::DuplicateCancel => LauncherEvent::DuplicateCancel,
                LauncherUiEvent::DuplicateKeepBoth => LauncherEvent::DuplicateKeepBoth,
                LauncherUiEvent::DuplicateReplace => LauncherEvent::DuplicateReplace,
                LauncherUiEvent::KeepArchive => LauncherEvent::KeepArchive,
                LauncherUiEvent::DeleteArchive => LauncherEvent::DeleteArchive,
                LauncherUiEvent::OpenGameSettings(at) => LauncherEvent::OpenGameSettings(at),
                LauncherUiEvent::OpenSaves(at) => LauncherEvent::OpenSaves(at),
                LauncherUiEvent::OpenPatches(at) => LauncherEvent::OpenPatches(at),
                LauncherUiEvent::ExportSaves => LauncherEvent::ExportSaves,
                LauncherUiEvent::ImportSavesFolder => LauncherEvent::ImportSavesFolder,
                LauncherUiEvent::ImportSavesFile => LauncherEvent::ImportSavesFile,
                LauncherUiEvent::UndoSaves => LauncherEvent::UndoSaves,
                LauncherUiEvent::RestoreSaveCopy(at) => LauncherEvent::RestoreSaveCopy(at),
                LauncherUiEvent::AddHomeShortcut(at) => LauncherEvent::AddHomeShortcut(at),
                LauncherUiEvent::AddPatchFolder => LauncherEvent::AddPatchFolder,
                LauncherUiEvent::AddPatchFile => LauncherEvent::AddPatchFile,
                LauncherUiEvent::TogglePatch(at) => LauncherEvent::TogglePatch(at),
                LauncherUiEvent::MovePatchUp(at) => LauncherEvent::MovePatchUp(at),
                LauncherUiEvent::MovePatchDown(at) => LauncherEvent::MovePatchDown(at),
                LauncherUiEvent::RemovePatch(at) => LauncherEvent::RemovePatch(at),
                LauncherUiEvent::ResetPatches => LauncherEvent::ResetPatches,
                LauncherUiEvent::ConfirmSavesImport => LauncherEvent::ConfirmSavesImport,
                LauncherUiEvent::DeclineSavesImport => LauncherEvent::DeclineSavesImport,
                LauncherUiEvent::AllowSharedFolder => LauncherEvent::AllowSharedFolder,
                LauncherUiEvent::SkipSharedFolder => LauncherEvent::SkipSharedFolder,
                LauncherUiEvent::ToggleFavorite(at) => LauncherEvent::ToggleFavorite(at),
                LauncherUiEvent::ChangeIcon => LauncherEvent::ChangeIcon,
                LauncherUiEvent::SaveDetails(at) => LauncherEvent::SaveDetails(at),
                LauncherUiEvent::OpenDetails(at) => LauncherEvent::OpenDetails(at),
                // Packaging games and opening their folders are the desktop shelf's: the sheet and
                // the menu that send these are off here.
                LauncherUiEvent::OpenGameFolder(_)
                | LauncherUiEvent::OpenSavesFolder(_)
                | LauncherUiEvent::OpenPackage(_)
                | LauncherUiEvent::RunPackage(_)
                | LauncherUiEvent::OpenPackageFolder
                | LauncherUiEvent::PackagePreset(_)
                | LauncherUiEvent::SavePackageProfile => continue,
                LauncherUiEvent::Option(at) => match self.options.get(at) {
                    Some(option) => option.event,
                    None => continue,
                },
                LauncherUiEvent::DismissMessage => {
                    self.set_message(None);
                    continue;
                }
            };
            self.events.push_back(mapped);
            self.dirty = true;
        }
    }

    /// Shows the progress of the import of `name`; the Cancel button asks to stop it.
    pub fn show_import(&mut self, name: &str) {
        self.show_task(tr::messages_adding_name(name));
    }

    /// Shows the removal of `name`: a progress bar without a Cancel button, as a game half
    /// deleted is no game.
    pub fn show_removal(&mut self, name: &str) {
        self.show_task(tr::messages_removing_name_2(name));
        self.set_import_cancellable(false);
    }

    /// Whether the Cancel button of the work shown is up; false while a removal runs.
    pub fn is_import_cancellable(&self) -> bool {
        self.screen.import_cancellable()
    }

    /// Shows or hides the Cancel button of the work shown.
    pub fn set_import_cancellable(&mut self, cancellable: bool) {
        self.screen.set_import_cancellable(cancellable);
        self.dirty = true;
    }

    /// Which controls the footer hints are for.
    pub fn input_hint_mode(&self) -> InputHintMode {
        self.screen.input_hint_mode()
    }

    /// Hints at the keys of `mode`'s controls; a change is drawn at the next frame.
    pub fn set_input_hint_mode(&mut self, mode: InputHintMode) {
        if self.screen.input_hint_mode() != mode {
            self.screen.set_input_hint_mode(mode);
            self.dirty = true;
        }
    }

    /// Names the buttons of the controller's hints for the layout the player has (`swapped`: the
    /// right button confirms); a change is drawn at the next frame.
    pub fn set_pad_swap(&mut self, swapped: bool) {
        self.screen.set_pad_swap(swapped);
        self.dirty |= self.screen.has_fresh_frame();
    }

    /// Shows the progress of work called `title` (with a Cancel button), like an import.
    pub fn show_task(&mut self, title: String) {
        let shown = ImportShown::starting(title);
        self.set_message(None);
        self.screen.set_import(Some(&shown));
        self.import = Some(shown);
        self.dirty = true;
    }

    /// Puts up the loading screen of game `index`, which is starting.
    pub fn show_loading(&mut self, index: usize) {
        self.set_message(None);
        self.screen.set_loading(Some(index));
        self.dirty = true;
    }

    /// Takes the loading screen down.
    pub fn end_loading(&mut self) {
        if self.screen.is_loading() {
            self.screen.set_loading(None);
            self.dirty = true;
        }
    }

    /// Whether a game's loading screen is up.
    pub fn is_loading(&self) -> bool {
        self.screen.is_loading()
    }

    /// Moves the progress bar of the import shown.
    pub fn set_import_progress(&mut self, progress: Progress) {
        let Some(shown) = &mut self.import else {
            return;
        };
        if shown.follow(&progress) {
            self.screen.set_import(Some(shown));
            self.dirty = true;
        }
    }

    /// Takes the import off the screen.
    pub fn end_import(&mut self) {
        if self.import.take().is_some() {
            self.screen.set_import(None);
            self.dirty = true;
        }
    }

    /// The title of the work the progress bar shows (`Starting <game>...`, `Removing <game>`), if
    /// any.
    pub fn import_title(&self) -> Option<&str> {
        self.import.as_ref().map(|shown| shown.title.as_str())
    }

    /// Returns whether an import is running.
    pub fn is_importing(&self) -> bool {
        self.import.is_some()
    }

    /// Whether a sheet or a question is up over the library.
    pub fn has_dialog(&self) -> bool {
        self.screen.has_dialog()
    }

    /// The Back key: closes the sheet that is up, or asks to cancel the import. False when the
    /// screen shows only the library, so that Back leaves the app.
    pub fn back(&mut self) -> bool {
        let handled = self.screen.back();
        self.pull_events();
        self.dirty |= handled;
        handled
    }

    /// Time passes: Slint's timers (a long press on a card) and animations (a flick) run.
    pub fn advance(&mut self, elapsed: Duration) {
        self.screen.advance(elapsed);
        self.drop_covered_finger();
        // A notice that went by itself is gone from here too.
        if self.notice && self.message.is_some() && !self.screen.has_message() {
            self.message = None;
            self.notice = false;
            self.dirty = true;
        }
    }

    /// Whether the progress bar sweeps (the work has no total yet).
    pub fn is_import_indeterminate(&self) -> bool {
        self.screen.is_import_indeterminate()
    }

    /// Whether something on the screen moves (a spinner, a sweeping bar, a flick), so that the
    /// app draws it again at the display's pace even between two ticks of the work.
    pub fn is_animating(&self) -> bool {
        self.screen.is_animating()
    }

    /// True when something changed that the screen must draw again; it is drawn then, into the
    /// screen's own buffer, so the next [`Self::draw`] only copies it.
    pub fn take_dirty(&mut self) -> bool {
        self.pull_events();
        let drew = self.screen.refresh();
        let marked = std::mem::take(&mut self.dirty);
        drew || marked || self.screen.is_animating()
    }

    /// The window changed size: the cards are laid out again. The same size changes nothing, and
    /// the finger and the sheets stay as they are.
    pub fn resize(&mut self, width: u32, height: u32) {
        if self.screen.size() == (width, height) {
            return;
        }
        self.release();
        self.screen.resize(width, height);
        self.dirty = true;
    }

    /// The window size the screen is laid out for.
    pub fn size(&self) -> (u32, u32) {
        self.screen.size()
    }

    /// Takes the finger away when a sheet or a question came up under it, as a long press on a
    /// card brings the game's sheet up: what it pressed is covered, so the screen lets go of it
    /// now and hears no more of it. The next tap then belongs to the sheet, whether or not this
    /// finger's lift ever arrives.
    fn drop_covered_finger(&mut self) {
        if !self.pressed_on_dialog && self.screen.has_dialog() {
            self.release();
        }
    }

    /// Lets go of the finger that is down (the activity went to the background).
    pub fn release(&mut self) {
        if self.finger.take().is_some() {
            self.screen.dispatch_pointer(0.0, 0.0, PointerPhase::Cancel);
            self.dirty = true;
        }
    }

    /// A touch: the first finger is the screen's pointer. What it taps, drags or holds comes out
    /// as events ([`Self::take_event`]).
    pub fn on_touch(&mut self, id: u64, phase: TouchPhase, x: f64, y: f64) {
        #[allow(clippy::cast_possible_truncation)]
        let (x, y) = (x as f32, y as f32);
        // A press in between two ticks can find the sheet already up.
        if phase != TouchPhase::Started {
            self.drop_covered_finger();
        }
        match phase {
            TouchPhase::Started if self.finger.is_none() => {
                self.finger = Some(id);
                self.pressed_on_dialog = self.screen.has_dialog();
                self.screen.dispatch_pointer(x, y, PointerPhase::Press);
            }
            TouchPhase::Moved if self.finger == Some(id) => {
                self.screen.dispatch_pointer(x, y, PointerPhase::Move);
            }
            TouchPhase::Ended if self.finger == Some(id) => {
                self.finger = None;
                self.screen.dispatch_pointer(x, y, PointerPhase::Release);
            }
            TouchPhase::Cancelled if self.finger == Some(id) => {
                self.finger = None;
                self.screen.dispatch_pointer(x, y, PointerPhase::Cancel);
            }
            _ => return,
        }
        self.dirty = true;
        self.pull_events();
    }

    /// Whether a text field of the screen (the search) has the focus: the soft keyboard is up.
    pub fn wants_text_input(&self) -> bool {
        self.screen.wants_text_input()
    }

    /// Types `text` into the field that has the focus.
    pub fn type_text(&mut self, text: &str) {
        self.screen.type_text(text);
        self.dirty = true;
    }

    /// Deletes the character before the cursor of the field that has the focus.
    pub fn backspace(&mut self) {
        self.screen.backspace();
        self.dirty = true;
    }

    /// Draws the screen into the `width` x `height` pixels of `pixels`, `0x00RRGGBB` each.
    pub fn draw(&mut self, pixels: &mut [u32], width: u32, height: u32) {
        if pixels.len() < width as usize * height as usize {
            return;
        }
        self.screen.render(pixels, width, height);
    }

    /// The frame [`Self::draw`] writes, as the screen holds it (see
    /// [`SlintLauncher::frame_bytes`]).
    pub fn frame_bytes(&mut self, width: u32, height: u32) -> &[u8] {
        self.screen.frame_bytes(width, height)
    }

    /// The frame to upload to a front end that already holds the picture `held` (the generation
    /// and size of it, if it holds one), with the generation to remember; `None` when that copy
    /// is still the screen's picture. The screen behind the settings stands still, and a
    /// window's worth of pixels uploaded again at every step of a scroll over it is what a
    /// phone cannot afford.
    pub fn frame_to_upload(
        &mut self,
        width: u32,
        height: u32,
        held: Option<(u64, (u32, u32))>,
    ) -> Option<(&[u8], u64)> {
        self.screen.resize(width, height);
        self.screen.refresh();
        let generation = self.screen.frame_generation();
        if held == Some((generation, (width, height))) {
            return None;
        }
        Some((self.screen.frame_bytes(width, height), generation))
    }

    /// The words of the question or sheet that is up (see [`SlintLauncher::dialog_text`]).
    #[cfg(test)]
    pub fn dialog_text_for_test(&self) -> String {
        self.screen.dialog_text()
    }

    #[cfg(test)]
    pub fn saves_note_for_test(&self) -> String {
        self.screen.saves_note()
    }

    /// Closes the question about a game that is in the library already.
    pub fn close_duplicate(&mut self) {
        self.dirty = true;
        self.screen.close_duplicate();
    }

    /// The window pixel at the middle of `which`, as the screen is laid out now.
    pub fn spot(&mut self, which: LauncherSpot) -> (f64, f64) {
        self.pull_events();
        self.screen.refresh();
        let (x, y) = self.screen.spot(which);
        (f64::from(x), f64::from(y))
    }

    /// Stars the games whose slug is in `slugs` and takes the star from the others.
    pub fn set_favorites(&mut self, slugs: &[String]) {
        let mut changed = false;
        for game in &mut self.games {
            let starred = slugs.contains(&game.slug);
            changed |= game.is_favorite != starred;
            game.is_favorite = starred;
        }
        if changed {
            self.push_games();
        }
    }

    /// What the details sheet holds: the typed title and version, and what to do to the icon.
    pub fn details_form(&self) -> DetailsForm {
        self.screen.details_form()
    }

    /// Shows `bytes`, the image the player picked, as the icon the details sheet will save. False
    /// when they are no image.
    pub fn set_details_icon(&mut self, bytes: Vec<u8>) -> bool {
        self.dirty = true;
        self.screen.set_details_icon(bytes)
    }

    // ----- a controller on the library -----

    /// How many cards a row of the library holds.
    pub fn columns(&self) -> usize {
        self.screen.columns()
    }

    /// The card the controller's focus is on, a place among the cards shown; -1 for none.
    pub fn focused_index(&self) -> i32 {
        self.screen.focused_index()
    }

    /// Moves the focus one card (`dx`, +1 right, -1 left) or one row (`dy`) on; a sheet or a
    /// question that is up keeps the focus where it is.
    pub fn move_focus(&mut self, dx: i32, dy: i32) {
        if self.screen.has_dialog() && !self.screen.sheet_has_keys() {
            return;
        }
        let columns = self.screen.columns();
        match (dx.signum(), dy.signum()) {
            (1, _) => self.screen.focus_next(),
            (-1, _) => self.screen.focus_prev(),
            (_, 1) => self.screen.focus_down(columns),
            (_, -1) => self.screen.focus_up(columns),
            _ => {}
        }
        self.dirty = true;
    }

    /// The controller's confirm button; see [`SlintLauncher::press_primary`].
    pub fn press_primary(&mut self) -> bool {
        let acted = self.screen.press_primary();
        self.pull_events();
        self.dirty |= acted;
        acted
    }

    /// The controller's cancel button: closes the sheet or question that is up, else closes the
    /// search row. False when there was nothing to close.
    pub fn cancel(&mut self) -> bool {
        let closed = if self.screen.has_dialog() {
            self.screen.back()
        } else if self.screen.is_search_open() {
            self.screen.toggle_search();
            true
        } else {
            false
        };
        self.pull_events();
        self.dirty |= closed;
        closed
    }

    /// The controller's X button: the search row comes out, or goes.
    pub fn toggle_search(&mut self) {
        self.screen.toggle_search();
        self.dirty = true;
    }

    /// The controller's Y button: the sheet of the game under the focus.
    pub fn open_focused_actions(&mut self) -> bool {
        let opened = self.screen.open_focused_actions();
        self.dirty |= opened;
        opened
    }

    /// The controller's Select button: the shelf and the list swap.
    pub fn toggle_layout(&mut self) {
        self.screen.toggle_layout();
        self.dirty = true;
    }

    /// The controller's shoulder buttons: the order of the games steps on or back.
    pub fn step_sort(&mut self, forward: bool) {
        if self.screen.has_dialog() {
            return;
        }
        self.screen.step_sort(forward);
        self.dirty = true;
    }

    /// Says what the game `slug` reads, in words; `None` forgets it. The details sheet lists it.
    pub fn set_controls(&mut self, slug: &str, summary: Option<&str>) {
        self.screen.set_controls(slug, summary);
        self.dirty = true;
    }

    /// Names `release` on the line below the shelf, or takes the line away.
    pub fn set_update(&mut self, release: Option<&wolf_host::update_check::Release>) {
        let before = self.screen.update_line();
        self.screen.set_update(release);
        self.dirty |= before != self.screen.update_line();
    }

    /// The words of that line while it shows.
    pub fn update_line(&self) -> Option<String> {
        self.screen.update_line()
    }

    /// Whether the search row is out.
    pub fn is_search_open(&self) -> bool {
        self.screen.is_search_open()
    }

    /// The games' cards the search shows, as places of the list.
    pub fn shown_games(&self) -> Vec<usize> {
        self.screen.shown_games()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    const SIZE: (u32, u32) = (1060, 2376);

    fn descriptor(title: &str) -> GameDescriptor {
        GameDescriptor {
            title: title.to_owned(),
            slug: title.to_lowercase(),
            icon: None,
            source_path: std::path::PathBuf::from(format!("/games/{title}")),
            is_archive: false,
            engine_version: "WOLF RPG v3.50".to_owned(),
            game_version: None,
            is_installable: false,
            is_favorite: false,
            is_new: false,
            last_played: None,
        }
    }

    fn scene(count: usize) -> LauncherScene {
        let games = (0..count)
            .map(|at| descriptor(&format!("Game {at}")))
            .collect();
        LauncherScene::new(games, SIZE.0, SIZE.1)
    }

    /// The settings scroll over a library that stands still. The screen behind them is as large
    /// as the window, and handing it to the GPU again at every step of that scroll is what made
    /// it run at half the screen's rate on a phone.
    #[test]
    fn a_library_that_stands_still_is_not_uploaded_again() {
        let mut scene = scene(30);
        scene.take_dirty();
        let (_, first) = scene
            .frame_to_upload(SIZE.0, SIZE.1, None)
            .expect("a front end that holds no picture is given one");
        let held = Some((first, SIZE));
        for _ in 0..3 {
            // What the loop does at each turn, the settings open over the screen.
            scene.take_dirty();
            assert!(scene.frame_to_upload(SIZE.0, SIZE.1, held).is_none());
        }
        // Drawn anew, it is uploaded again.
        let at = (SIZE.0.cast_signed() / 2, SIZE.1.cast_signed() / 2);
        assert!(scene.scroll(at.0, at.1, 0.0, -96.0));
        scene.take_dirty();
        let (_, next) = scene
            .frame_to_upload(SIZE.0, SIZE.1, held)
            .expect("a screen that scrolled is uploaded");
        assert_ne!(next, first);
        // A front end that holds another size of it is given this one.
        let other = Some((next, (SIZE.0, SIZE.1 - 1)));
        assert!(scene.frame_to_upload(SIZE.0, SIZE.1, other).is_some());
    }

    /// Taps `which`. A shelf tile has no dots: its `CardMenu` spot is the tile's well, which is
    /// held past the long press before it is let go, as a finger does.
    fn tap(scene: &mut LauncherScene, which: LauncherSpot) {
        scene.take_dirty();
        let (x, y) = scene.spot(which);
        let held = match which {
            LauncherSpot::CardMenu(at) => scene.spot(LauncherSpot::Card(at)).0 == x,
            _ => false,
        };
        scene.on_touch(1, TouchPhase::Started, x, y);
        if held {
            // Slint's long press runs on the wall clock: tick in steps, as frames do.
            for _ in 0..7 {
                std::thread::sleep(Duration::from_millis(100));
                scene.on_touch(1, TouchPhase::Moved, x, y);
                scene.advance(Duration::from_millis(100));
                scene.take_dirty();
            }
        }
        scene.on_touch(1, TouchPhase::Ended, x, y);
        scene.take_dirty();
    }

    /// The phone lost the tap after a long press, or started the game under the sheet with it.
    /// Once a sheet is up the finger that was down before it is no longer the screen's: its
    /// lift does nothing, and the next tap works even if that lift never comes.
    #[test]
    fn a_long_press_takes_the_finger_so_the_next_tap_is_the_sheets() {
        for count in [3, 30] {
            let mut scene = scene(count);
            scene.take_dirty();
            let (x, y) = scene.spot(LauncherSpot::Card(1));
            scene.on_touch(1, TouchPhase::Started, x, y);
            for _ in 0..7 {
                std::thread::sleep(Duration::from_millis(100));
                scene.advance(Duration::from_millis(100));
                scene.take_dirty();
            }
            assert!(scene.has_dialog(), "{count} games: the sheet is up");
            while scene.take_event().is_some() {}
            tap(&mut scene, LauncherSpot::FavoriteRow);
            assert!(
                matches!(scene.take_event(), Some(LauncherEvent::ToggleFavorite(_))),
                "{count} games: the tap on the sheet's row"
            );
        }
    }

    /// Answers the screen as the app does after a touch: a sheet that came up asks for its
    /// saves and patches. Returns whether a game was asked for.
    fn answer(scene: &mut LauncherScene) -> bool {
        let mut launched = false;
        while let Some(event) = scene.take_event() {
            match event {
                LauncherEvent::OpenSaves(at) => scene.show_saves(at, SavesView::default()),
                LauncherEvent::OpenPatches(at) => scene.show_patches(at, Vec::new()),
                LauncherEvent::Launch(_) => launched = true,
                _ => {}
            }
        }
        launched
    }

    /// On a phone the long press is as likely to run out as a finger's own movement arrives as
    /// between two frames. The sheet's saves then come in with the finger still down, and the
    /// next tap over the held tile started its game.
    #[test]
    fn a_long_press_that_runs_out_as_the_finger_moves_leaves_no_press_behind() {
        let mut scene = scene(3);
        scene.set_saves_available(true);
        scene.set_patches_available(true);
        scene.take_dirty();
        let (x, y) = scene.spot(LauncherSpot::Card(1));
        scene.on_touch(1, TouchPhase::Started, x, y);
        answer(&mut scene);
        std::thread::sleep(Duration::from_millis(600));
        scene.on_touch(1, TouchPhase::Moved, x, y);
        answer(&mut scene);
        assert!(scene.has_dialog(), "the sheet is up");
        scene.on_touch(1, TouchPhase::Ended, x, y);
        answer(&mut scene);
        scene.take_dirty();

        // Over the held tile, under the sheet.
        scene.on_touch(1, TouchPhase::Started, x, y);
        let mut launched = answer(&mut scene);
        scene.on_touch(1, TouchPhase::Ended, x, y);
        launched |= answer(&mut scene);
        assert!(!launched, "the tap went to the card under the sheet");
    }

    #[test]
    fn a_sheet_filled_while_a_finger_is_on_it_keeps_the_finger() {
        let mut scene = scene(3);
        scene.show_saves(1, SavesView::default());
        scene.take_dirty();
        let (x, y) = scene.spot(LauncherSpot::FavoriteRow);
        while scene.take_event().is_some() {}
        scene.on_touch(1, TouchPhase::Started, x, y);
        scene.show_saves(1, SavesView::default());
        scene.show_patches(1, Vec::new());
        scene.on_touch(1, TouchPhase::Ended, x, y);
        let events: Vec<LauncherEvent> = std::iter::from_fn(|| scene.take_event()).collect();
        assert!(
            events.contains(&LauncherEvent::ToggleFavorite(1)),
            "the tap was lost: {events:?}"
        );
    }

    #[test]
    fn a_library_read_again_under_a_finger_on_a_sheet_leaves_no_press_behind() {
        let mut scene = scene(3);
        scene.show_saves(1, SavesView::default());
        scene.take_dirty();
        let row = scene.spot(LauncherSpot::FavoriteRow);
        scene.on_touch(1, TouchPhase::Started, row.0, row.1);
        scene.set_games(scene.games().to_vec());
        assert!(scene.has_dialog(), "the sheet stays up");
        scene.on_touch(1, TouchPhase::Ended, row.0, row.1);
        scene.take_dirty();
        while scene.take_event().is_some() {}

        // Away from the row that was held: the press must not still be that row's.
        tap(&mut scene, LauncherSpot::Play);
        assert_eq!(scene.take_event(), Some(LauncherEvent::Launch(1)));
    }

    #[test]
    fn a_tap_on_a_card_is_a_launch_event() {
        let mut scene = scene(3);
        tap(&mut scene, LauncherSpot::Card(2));
        assert_eq!(scene.take_event(), Some(LauncherEvent::Launch(2)));
        assert_eq!(scene.take_event(), None);
    }

    #[test]
    fn the_install_sheet_and_the_archive_question_come_out_as_events() {
        let mut games = vec![descriptor("Plain")];
        let mut packed = descriptor("Packed");
        packed.is_archive = true;
        packed.is_installable = true;
        packed.source_path = std::path::PathBuf::from("/games/Packed.7z");
        games.push(packed);
        let mut scene = LauncherScene::new(games, SIZE.0, SIZE.1);
        // "Packed" sorts before "Plain": card 0, the second of the list.
        tap(&mut scene, LauncherSpot::Card(0));
        assert_eq!(scene.take_event(), None, "a tap opens the sheet");
        assert!(scene.has_dialog());
        tap(&mut scene, LauncherSpot::Play);
        assert_eq!(scene.take_event(), Some(LauncherEvent::InstallGame(1)));
        scene.ask_delete_archive("Packed", std::path::Path::new("/games/Packed.7z"));
        assert!(scene.has_dialog());
        tap(&mut scene, LauncherSpot::KeepArchive);
        assert_eq!(scene.take_event(), Some(LauncherEvent::KeepArchive));
        scene.ask_delete_archive("Packed", std::path::Path::new("/games/Packed.7z"));
        tap(&mut scene, LauncherSpot::DeleteArchive);
        assert_eq!(scene.take_event(), Some(LauncherEvent::DeleteArchive));
    }

    #[test]
    fn the_buttons_come_out_as_the_events_of_the_app() {
        let mut scene = scene(2);
        tap(&mut scene, LauncherSpot::Settings);
        assert_eq!(scene.take_event(), Some(LauncherEvent::OpenSettings));
        tap(&mut scene, LauncherSpot::Add);
        assert!(scene.has_dialog());
        tap(&mut scene, LauncherSpot::AddFolder);
        assert_eq!(scene.take_event(), Some(LauncherEvent::PickFolder));
        tap(&mut scene, LauncherSpot::Add);
        tap(&mut scene, LauncherSpot::AddFile);
        assert_eq!(scene.take_event(), Some(LauncherEvent::PickFile));
    }

    #[test]
    fn the_layout_switch_changes_the_views_and_both_still_launch_and_open_actions() {
        let mut scene = scene(4);
        let shelf = (
            scene.spot(LauncherSpot::Card(0)),
            scene.spot(LauncherSpot::Card(1)),
        );
        assert_eq!(shelf.0.1, shelf.1.1, "the shelf puts two on a row");
        tap(&mut scene, LauncherSpot::LayoutToggle);
        assert_eq!(scene.take_event(), None, "a switch launches nothing");
        let list = (
            scene.spot(LauncherSpot::Card(0)),
            scene.spot(LauncherSpot::Card(1)),
        );
        assert_eq!(list.0.0, list.1.0, "the list is one column");
        assert!(list.1.1 > list.0.1, "{list:?}");
        for at in 0..4 {
            tap(&mut scene, LauncherSpot::Card(at));
            assert_eq!(scene.take_event(), Some(LauncherEvent::Launch(at)));
            tap(&mut scene, LauncherSpot::CardMenu(at));
            assert!(scene.has_dialog(), "the dots of row {at} open the actions");
            tap(&mut scene, LauncherSpot::Play);
            assert_eq!(scene.take_event(), Some(LauncherEvent::Launch(at)));
        }
        tap(&mut scene, LauncherSpot::LayoutToggle);
        assert_eq!(
            scene.spot(LauncherSpot::Card(0)),
            shelf.0,
            "back on the shelf"
        );
    }

    #[test]
    fn the_favorite_row_and_the_details_sheet_come_out_as_events() {
        let mut scene = scene(2);
        tap(&mut scene, LauncherSpot::CardMenu(0));
        tap(&mut scene, LauncherSpot::FavoriteRow);
        assert_eq!(scene.take_event(), Some(LauncherEvent::ToggleFavorite(0)));
        assert!(
            scene.back(),
            "the sheet stays after the star; Back closes it"
        );
        tap(&mut scene, LauncherSpot::CardMenu(1));
        tap(&mut scene, LauncherSpot::EditRow);
        assert_eq!(
            scene.take_event(),
            Some(LauncherEvent::OpenDetails(1)),
            "the sheet opens and asks what the game reads; nothing is saved yet"
        );
        assert_eq!(scene.take_event(), None);
        tap(&mut scene, LauncherSpot::ChangeIcon);
        assert_eq!(scene.take_event(), Some(LauncherEvent::ChangeIcon));
        tap(&mut scene, LauncherSpot::SaveDetails);
        assert_eq!(scene.take_event(), Some(LauncherEvent::SaveDetails(1)));
        let form = scene.details_form();
        assert_eq!(form.title, "Game 1");
    }

    #[test]
    fn the_options_answer_with_their_own_events() {
        let rows = [
            SettingsRow {
                label: "Soundfont",
                value: "Built-in".to_owned(),
                choices: vec![RowChoice {
                    label: "Choose a file",
                    event: LauncherEvent::ChooseSoundFont,
                    detail: None,
                }],
                tap: None,
            },
            SettingsRow {
                label: "Shared folder",
                value: "Off, tap to allow".to_owned(),
                choices: Vec::new(),
                tap: Some(LauncherEvent::AllowSharedFolder),
            },
        ];
        let options = OptionRow::from_rows(&rows);
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].label, "Choose a file");
        assert_eq!(options[0].detail, "Soundfont: Built-in");
        assert_eq!(options[1].label, "Shared folder");
        let mut scene = scene(1);
        scene.set_options(options);
        tap(&mut scene, LauncherSpot::Options);
        tap(&mut scene, LauncherSpot::Option(1));
        assert_eq!(scene.take_event(), Some(LauncherEvent::AllowSharedFolder));
        tap(&mut scene, LauncherSpot::Options);
        tap(&mut scene, LauncherSpot::Option(0));
        assert_eq!(scene.take_event(), Some(LauncherEvent::ChooseSoundFont));
    }

    #[test]
    fn a_choice_keeps_its_own_subtitle_when_it_has_one() {
        let rows = [SettingsRow {
            label: "Soundfont",
            value: "FluidR3_GM.sf2 (148.4 MB)".to_owned(),
            choices: vec![
                RowChoice {
                    label: "Choose a file",
                    event: LauncherEvent::ChooseSoundFont,
                    detail: None,
                },
                RowChoice {
                    label: "Use the built-in one",
                    event: LauncherEvent::UseBuiltinSoundFont,
                    detail: Some("Soundfont: Built-in (microGM)"),
                },
            ],
            tap: None,
        }];
        let options = OptionRow::from_rows(&rows);
        assert_eq!(options[0].detail, "Soundfont: FluidR3_GM.sf2 (148.4 MB)");
        assert_eq!(options[1].detail, "Soundfont: Built-in (microGM)");
    }

    #[test]
    fn the_saves_and_patches_sheets_are_open_while_the_screen_shows_them() {
        let mut scene = scene(2);
        assert!(!scene.is_saves_open() && !scene.is_patches_open());
        scene.show_saves(
            1,
            SavesView {
                can_undo: false,
                ..SavesView::default()
            },
        );
        assert_eq!(scene.saves_game(), Some(1));
        assert!(scene.has_dialog());
        assert!(scene.back());
        assert_eq!(scene.saves_game(), None);
        scene.show_patches(
            0,
            vec![PatchRow {
                name: "Fixes".to_owned(),
                enabled: true,
            }],
        );
        assert_eq!(scene.patches_game(), Some(0));
        assert_eq!(scene.patch_rows().len(), 1);
        assert!(scene.back());
        assert!(!scene.is_patches_open());
        assert!(!scene.back(), "Back on the bare library leaves");
    }

    #[test]
    fn the_import_progress_shows_and_ends() {
        let mut scene = scene(1);
        scene.set_message(Some("old".to_owned()));
        scene.show_import("Game");
        assert!(scene.is_importing());
        assert_eq!(scene.message(), None, "an import clears the line");
        scene.set_import_progress(Progress {
            files_done: 1,
            files_total: 4,
            bytes_done: 10,
            bytes_total: 40,
        });
        tap(&mut scene, LauncherSpot::CancelImport);
        assert_eq!(scene.take_event(), Some(LauncherEvent::CancelImport));
        assert!(scene.is_importing(), "the app takes the bar down");
        scene.end_import();
        assert!(!scene.is_importing());
    }

    #[test]
    fn dismissing_the_message_clears_it() {
        let mut scene = scene(1);
        scene.set_notice("Added".to_owned());
        assert!(scene.is_notice());
        assert_eq!(scene.message(), Some("Added"));
        scene.set_message(Some("failed".to_owned()));
        assert!(!scene.is_notice());
    }

    #[test]
    fn a_removal_shows_progress_without_a_cancel_button_and_takes_it_down_at_the_end() {
        let mut scene = scene(2);
        assert!(scene.is_import_cancellable());
        scene.show_removal("Game 0");
        assert!(scene.is_importing());
        assert!(
            !scene.is_import_cancellable(),
            "a half-deleted game is no game"
        );
        scene.end_import();
        assert!(!scene.is_importing());
        assert!(
            scene.is_import_cancellable(),
            "the next work can be cancelled"
        );
        // An import shown after it is cancellable again.
        scene.show_import("Game 1");
        assert!(scene.is_import_cancellable());
    }

    #[test]
    fn the_hints_follow_the_input_in_use_and_start_for_touch() {
        let mut scene = scene(1);
        assert_eq!(scene.input_hint_mode(), InputHintMode::Touch);
        scene.set_input_hint_mode(InputHintMode::Controller);
        assert_eq!(scene.input_hint_mode(), InputHintMode::Controller);
    }

    #[test]
    fn removing_a_game_in_the_shared_folder_says_so() {
        let mut scene = scene(0);
        let mut game = descriptor("Shared");
        game.source_path = std::path::PathBuf::from("/storage/shared/Shared");
        scene.set_shared_games_dir(Some(std::path::PathBuf::from("/storage/shared")));
        assert!(
            scene
                .remove_note(Some(&game))
                .contains("from shared storage")
        );
        assert_eq!(
            scene.remove_note(Some(&descriptor("Own"))),
            tr::messages_this_deletes_the_game_s()
        );
    }

    #[test]
    fn a_second_finger_is_not_the_pointer() {
        let mut scene = scene(3);
        scene.take_dirty();
        let (x, y) = scene.spot(LauncherSpot::Card(0));
        scene.on_touch(1, TouchPhase::Started, x, y);
        scene.on_touch(2, TouchPhase::Started, x, y);
        scene.on_touch(2, TouchPhase::Ended, x, y);
        assert_eq!(scene.take_event(), None);
        scene.on_touch(1, TouchPhase::Ended, x, y);
        assert_eq!(scene.take_event(), Some(LauncherEvent::Launch(0)));
    }

    #[test]
    fn drawing_fills_the_pixels_and_a_short_buffer_is_left_alone() {
        let mut scene = scene(2);
        let mut pixels = vec![0u32; (SIZE.0 * SIZE.1) as usize];
        scene.draw(&mut pixels, SIZE.0, SIZE.1);
        assert!(pixels.iter().any(|&pixel| pixel != 0));
        assert!(pixels.iter().all(|&pixel| pixel >> 24 == 0));
        let mut short = vec![7u32; 10];
        scene.draw(&mut short, SIZE.0, SIZE.1);
        assert_eq!(short, vec![7u32; 10]);
    }
}
