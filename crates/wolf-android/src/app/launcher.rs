//! The library screen: its events, the pickers it opens, favorites and details, the settings and
//! storage rows, the SoundFont choice and the update check.

use super::*;
use wolf_host::update_check::{
    APP_VERSION, Release, UpdateStatus, is_project_link, known_release, line_release,
};
/// The rows of the options sheet that choose the folder of the games: the choice, and the way back
/// to the default folder while one was chosen.
pub(super) fn games_folder_rows(chosen: Option<String>) -> Vec<crate::launcher_scene::SettingsRow> {
    use crate::launcher_scene::SettingsRow;
    let mut rows = vec![SettingsRow {
        label: "Change Shared Games Folder",
        value: chosen.clone().unwrap_or_else(|| "Default".to_owned()),
        choices: Vec::new(),
        tap: Some(LauncherEvent::ChangeSharedFolder),
    }];
    if chosen.is_some() {
        rows.push(SettingsRow {
            label: "Use the Default Games Folder",
            value: "EasyWolf/Games".to_owned(),
            choices: Vec::new(),
            tap: Some(LauncherEvent::UseDefaultGamesFolder),
        });
    }
    rows
}

/// What the launcher says where there is no system picker to add games with.
const ADD_GAMES: &str = "Adding games is not possible here.";
/// What the launcher says where there is no system picker to add patches with.
const ADD_PATCHES: &str = "Adding patches is not possible here.";

impl MobileApp {
    /// The app that opens on the games of `library`; picking one starts it,
    /// and it returns to the list from the game's title.
    pub fn launcher(mut library: Box<dyn GameLibrary>) -> Self {
        // The list of the last time, where there is one: the screen does not wait for the
        // games to be read, which a check in the background does.
        let remembered = library.remembered();
        let mut app = Self::new(idle_host(), 60);
        let games = match &remembered {
            Some(_) => Vec::new(),
            None => library.scan(),
        };
        let mut scene = LauncherScene::new(games, 0, 0);
        let known = remembered.is_some();
        if let Some(list) = remembered {
            scene.show_shelved(list);
        }
        app.mode = Mode::Launcher(Box::new(scene));
        app.sync_quick_bar();
        app.shared_state = library.shared_folder();
        app.library = Some(library);
        if known {
            app.sync_available();
            app.check = app
                .library
                .as_mut()
                .and_then(|library| library.begin_check());
        } else {
            app.sync_patches();
            app.sync_saves();
            app.remember_games();
            app.just_listed = true;
        }
        app.sync_location();
        app
    }

    /// Sets the file picker the library's Add game button opens.
    pub fn set_picker(&mut self, picker: Arc<dyn Picker>) {
        self.picker = Some(picker);
        self.orientation_shown = None;
        self.sync_orientation();
        self.setup_about();
        self.sync_shortcuts();
    }

    /// Gives the settings the About section when the picker can open a link and fetch the newest
    /// release: the version, the repository button and the check.
    pub(super) fn setup_about(&mut self) {
        // A game packaged in its own APK has no library, and says nothing of this app's releases.
        let has = |ask: fn(&dyn Picker) -> bool| {
            self.library.is_some() && self.picker.as_ref().is_some_and(|picker| ask(&**picker))
        };
        let (links, updates) = (has(|p| p.can_open_url()), has(|p| p.can_fetch_release()));
        self.session
            .set_about((links || updates).then(|| wolf_host_ui::About {
                version: APP_VERSION.to_owned(),
                links,
                updates,
            }));
    }

    /// The look for a newer release that the app makes by itself when it starts: only if the
    /// player left "Check for Updates Automatically" on, and at most once a day. The button of
    /// the About section is not held to either.
    pub fn auto_check_for_updates(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        self.auto_check_for_updates_at(now);
    }

    /// [`Self::auto_check_for_updates`] at the Unix time `now`, in seconds.
    pub(super) fn auto_check_for_updates_at(&mut self, now: u64) {
        let Some(store) = &mut self.settings else {
            return;
        };
        // A version learned by an earlier run is named at once, before any look.
        let kept = store.settings();
        if kept.auto_check_updates
            && let Some(release) = known_release(&kept.known_update_tag, APP_VERSION)
        {
            self.session
                .set_update_status(UpdateStatus::Available(release));
        }
        if !store.settings().update_check_due(now) {
            return;
        }
        let can_fetch = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.can_fetch_release());
        if !can_fetch || self.update_check.is_running() {
            return;
        }
        // Written first: a check that fails (no network) still counts, or an offline phone would
        // ask at every start.
        if let Err(message) = store.set_last_update_check(now) {
            log::warn!("{message}");
        }
        self.start_update_check(false);
    }

    /// Looks for a newer release because the player pressed the button, in the background, and
    /// tells the About section how it went. Does nothing where the platform cannot reach the web.
    pub fn check_for_updates(&mut self) {
        self.start_update_check(true);
    }

    fn start_update_check(&mut self, asked: bool) {
        let Some(picker) = self
            .picker
            .clone()
            .filter(|picker| picker.can_fetch_release())
        else {
            return;
        };
        let before = self.session.update_status();
        if self
            .update_check
            .start(asked, before, move || picker.fetch_latest_release())
        {
            self.session.set_update_status(UpdateStatus::Checking);
            self.overlay_dirty = true;
        }
    }

    /// Takes the answer of the check for a newer release when it has come, and keeps the line of
    /// the library in step.
    pub(super) fn poll_update_check(&mut self) {
        if let Some(finished) = self.update_check.poll(APP_VERSION) {
            self.session.set_update_status(finished.status);
            if let Some(tag) = finished.learned
                && let Some(store) = &mut self.settings
                && let Err(message) = store.set_known_update(tag)
            {
                log::warn!("{message}");
            }
            self.overlay_dirty = true;
        }
        self.sync_update_line();
    }

    /// The newer release the library's line names: none in a packaged game (no library), or where
    /// no link can be opened.
    fn update_shown(&self) -> Option<Release> {
        self.library.as_ref()?;
        self.picker
            .as_ref()
            .filter(|picker| picker.can_open_url())?;
        line_release(
            self.session.update_status(),
            self.settings.as_ref()?.settings(),
            APP_VERSION,
        )
    }

    fn sync_update_line(&mut self) {
        let release = self.update_shown();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_update(release.as_ref());
        }
    }

    /// "View" on the line: the release's page in the browser.
    pub(super) fn view_update(&mut self) {
        if let (Some(release), Some(picker)) = (self.update_shown(), &self.picker) {
            picker.open_url(&release.url());
        }
    }

    /// "Dismiss" on the line: this version is not named again.
    pub(super) fn dismiss_update(&mut self) {
        if let Some(release) = self.update_shown()
            && let Some(store) = &mut self.settings
            && let Err(message) = store.set_dismissed_update(release.tag)
        {
            log::warn!("{message}");
        }
        self.sync_update_line();
    }

    /// "Export Logs": hands the log to the system's share sheet and tells the modal.
    fn export_logs(&mut self) {
        let text = crate::diagnostics::share_text(None);
        let shared = self
            .picker
            .as_ref()
            .is_some_and(|picker| picker.share_text(crate::diagnostics::SHARE_SUBJECT, &text));
        self.session.set_export_status(if shared {
            "Choose where to send easywolf.log"
        } else {
            "Sharing is not possible here"
        });
        self.overlay_dirty = true;
    }

    /// Does what the About section asked: opens the link, looks for a newer release.
    pub(super) fn serve_about(&mut self) {
        if let Some(url) = self.session.take_open_url() {
            match &self.picker {
                Some(picker) if is_project_link(&url) => picker.open_url(&url),
                _ => log::warn!("a link was not opened: {url}"),
            }
        }
        if self.session.take_update_check() {
            self.check_for_updates();
        }
        if self.session.take_log_export() {
            self.export_logs();
        }
        match self.session.take_storage_request() {
            Some(wolf_host_ui::StorageRequest::Change) => {
                if let Some(picker) = &self.picker {
                    picker.pick_folder();
                    self.awaiting_pick = Some(PickPurpose::GamesFolder);
                } else {
                    self.say("Choosing a folder is not possible here.");
                }
            }
            Some(wolf_host_ui::StorageRequest::UseDefault) => self.use_games_dir(None),
            None => {}
        }
    }

    /// Gives the settings the Storage card where the library can keep its games in a folder the
    /// player chooses: the folder in use, and whether the player chose it.
    pub(super) fn setup_storage(&mut self) {
        let storage = self
            .library
            .as_ref()
            .filter(|library| library.can_choose_games_dir())
            .map(|_| {
                let chosen = self
                    .settings
                    .as_ref()
                    .and_then(|store| store.settings().shared_games_dir.clone());
                wolf_host_ui::Storage {
                    custom: chosen.is_some(),
                    folder: chosen.unwrap_or_else(|| "EasyWolf/Games".to_owned()),
                }
            });
        self.session.set_storage(storage);
    }

    /// Carries out what the player chose in the screen's dialogs.
    pub(super) fn run_launcher_events(&mut self) {
        loop {
            let Mode::Launcher(scene) = &mut self.mode else {
                return;
            };
            let Some(event) = scene.take_event() else {
                return;
            };
            if self.refuse_while_busy(event) {
                continue;
            }
            if !matches!(self.mode, Mode::Launcher(_)) {
                return;
            }
            self.run_launcher_event(event);
        }
    }

    /// Carries out one choice of the launcher.
    // lint-complexity: allow(reason = "flat dispatch: one arm per launcher event")
    fn run_launcher_event(&mut self, event: LauncherEvent) {
        match event {
            LauncherEvent::Launch(index) => self.start_game(index),
            LauncherEvent::OpenDetails(index) => self.show_controls_for(index),
            LauncherEvent::PickFolder => {
                self.pick(PickPurpose::Game, |picker| picker.pick_folder(), ADD_GAMES)
            }
            LauncherEvent::PickFile => {
                self.pick(PickPurpose::Game, |picker| picker.pick_file(), ADD_GAMES)
            }
            LauncherEvent::CancelImport => self.cancel_jobs(),
            LauncherEvent::Remove(index) => self.remove_game(index),
            LauncherEvent::AddHomeShortcut(index) => self.add_home_shortcut(index),
            LauncherEvent::InstallGame(index) => self.install_game(index),
            LauncherEvent::ExtractGame(index) => self.extract_game(index),
            LauncherEvent::DuplicateCancel
            | LauncherEvent::DuplicateKeepBoth
            | LauncherEvent::DuplicateReplace => self.answer_duplicate(event),
            LauncherEvent::KeepArchive => self.pending_archive_cleanup = None,
            LauncherEvent::DeleteArchive => self.delete_archive(),
            LauncherEvent::OpenSettings => self.open_settings(),
            LauncherEvent::ViewUpdate => self.view_update(),
            LauncherEvent::DismissUpdate => self.dismiss_update(),
            LauncherEvent::OpenGameSettings(index) => self.open_game_settings(index),
            LauncherEvent::AllowSharedFolder => self.allow_shared_folder(),
            LauncherEvent::SkipSharedFolder => self.remember_shared_folder_asked(),
            LauncherEvent::ChooseSoundFont => self.pick(
                PickPurpose::SoundFont,
                |picker| picker.pick_soundfont(),
                "Choosing a SoundFont is not possible here.",
            ),
            LauncherEvent::UseBuiltinSoundFont => self.use_builtin_soundfont(),
            LauncherEvent::OpenPatches(index) => self.open_patches(index),
            LauncherEvent::AddPatchFolder => {
                self.pick(
                    PickPurpose::Patch,
                    |picker| picker.pick_folder(),
                    ADD_PATCHES,
                );
            }
            LauncherEvent::AddPatchFile => {
                self.pick(PickPurpose::Patch, |picker| picker.pick_file(), ADD_PATCHES);
            }
            LauncherEvent::TogglePatch(at) => self.change_patch(at, PatchChange::Toggle),
            LauncherEvent::MovePatchUp(at) => self.change_patch(at, PatchChange::Move(true)),
            LauncherEvent::MovePatchDown(at) => {
                self.change_patch(at, PatchChange::Move(false));
            }
            LauncherEvent::RemovePatch(at) => self.change_patch(at, PatchChange::Remove),
            LauncherEvent::ResetPatches => self.reset_patches(),
            LauncherEvent::OpenSaves(index) => self.open_saves(index),
            LauncherEvent::ExportSaves => self.ask_saves_export(),
            LauncherEvent::ImportSavesFolder | LauncherEvent::ImportSavesFile => {
                let folder = event == LauncherEvent::ImportSavesFolder;
                self.ask_saves_import(folder);
            }
            LauncherEvent::ConfirmSavesImport => match self.own_saves_asked.take() {
                Some((slug, found)) => self.import_own_saves(slug, found),
                None => self.start_saves_import(),
            },
            LauncherEvent::DeclineSavesImport => match self.own_saves_asked.take() {
                Some((slug, _)) => self.decline_own_saves(&slug),
                None => self.saves_pending = None,
            },
            LauncherEvent::UndoSaves => self.undo_saves(),
            LauncherEvent::RestoreSaveCopy(at) => self.restore_save_copy(at),
            LauncherEvent::ToggleFavorite(at) => self.toggle_favorite(at),
            LauncherEvent::ChangeIcon => self.pick(
                PickPurpose::Icon,
                |picker| picker.pick_image(),
                "Choosing an image is not possible here.",
            ),
            LauncherEvent::SaveDetails(at) => self.save_details(at),
            LauncherEvent::ChangeSharedFolder => self.pick(
                PickPurpose::GamesFolder,
                |picker| picker.pick_folder(),
                "Choosing a folder is not possible here.",
            ),
            LauncherEvent::UseDefaultGamesFolder => self.use_games_dir(None),
        }
    }

    /// Opens the system picker with `open` for `purpose`; where there is none, the launcher
    /// says `refusal`.
    fn pick(&mut self, purpose: PickPurpose, open: impl FnOnce(&dyn Picker), refusal: &str) {
        if let Some(picker) = &self.picker {
            open(picker.as_ref());
            self.awaiting_pick = Some(purpose);
        } else if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_message(Some(refusal.to_owned()));
        }
    }

    /// Cancels every job running: the game, patch and SoundFont imports and the saves jobs.
    fn cancel_jobs(&self) {
        if let Some(job) = &self.import {
            job.cancel();
        }
        if let Some(job) = &self.patch_job {
            job.cancel();
        }
        if let Some(job) = &self.soundfont_job {
            job.cancel();
        }
        if let Some(job) = &self.saves_plan {
            job.cancel();
        }
        if let Some(job) = &self.saves_import {
            job.cancel();
        }
        if let Some(job) = &self.saves_export {
            job.cancel();
        }
    }

    /// Takes the picker's answer when it has come and starts what it was opened for: the import of
    /// a game, or the copy of a SoundFont.
    pub(super) fn poll_picker(&mut self) {
        let Some(purpose) = self.awaiting_pick else {
            return;
        };
        let Some(picker) = self.picker.clone() else {
            self.awaiting_pick = None;
            return;
        };
        let Some(picked) = picker.take_picked() else {
            return;
        };
        self.awaiting_pick = None;
        match purpose {
            PickPurpose::Game => self.start_import(picker, picked),
            PickPurpose::SoundFont => self.start_soundfont(picker, picked),
            PickPurpose::Patch => self.start_patch_job(picker, picked),
            PickPurpose::SavesImport => self.start_saves_plan(picker, picked),
            PickPurpose::Icon => self.take_icon(&*picker, &picked),
            PickPurpose::GamesFolder => self.take_games_folder(&*picker, &picked),
        }
    }

    /// Keeps the games in the folder the player picked.
    pub(super) fn take_games_folder(&mut self, picker: &dyn Picker, picked: &Picked) {
        match picked.kind {
            PickedKind::Cancelled => {}
            PickedKind::Error => self.say("The folder picker could not be opened."),
            PickedKind::Folder => {
                let external = picker.external_storage_path().unwrap_or_default();
                match crate::location::tree_uri_to_path(&picked.uri, &external) {
                    Some(dir) => self.use_games_dir(Some(dir)),
                    None => self.say(
                        "That folder cannot be used. Pick a folder in the phone's storage or on an SD card, not the storage itself.",
                    ),
                }
            }
            _ => self.say("Pick a folder."),
        }
    }

    /// Keeps the games in `dir` (`None`: the default folder), remembers the choice, makes the
    /// folder and lists the library again.
    pub(super) fn use_games_dir(&mut self, dir: Option<PathBuf>) {
        let Some(library) = &mut self.library else {
            return;
        };
        if dir.is_some() && !library.can_choose_games_dir() {
            self.say(
                "Allow All files access first: the games folder is chosen in the shared folder.",
            );
            return;
        }
        if !library.set_custom_games_dir(dir.clone()) {
            self.say("The games folder cannot be changed here.");
            return;
        }
        library.prepare();
        let text = dir.as_ref().map(|dir| dir.to_string_lossy().into_owned());
        let saved = match &mut self.settings {
            Some(store) => store.set_shared_games_dir(text.clone()),
            None => Err("Settings cannot be kept on this device.".to_owned()),
        };
        self.setup_storage();
        self.refresh_games();
        match (saved, text) {
            (Err(message), _) => self.say(message),
            (Ok(()), Some(text)) => self.tell(format!("The games are kept in {text} now.")),
            (Ok(()), None) => self.tell("The games are kept in the default folder again."),
        }
    }

    /// Reads the image the player picked for the details sheet and shows it as the new icon.
    pub(super) fn take_icon(&mut self, picker: &dyn Picker, picked: &Picked) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let outcome = match picked.kind {
            PickedKind::Cancelled => return,
            PickedKind::File => read_picked_image(picker, picked).and_then(|bytes| {
                if scene.set_details_icon(bytes) {
                    Ok(())
                } else {
                    Err("That file is not an image the library can show.".to_owned())
                }
            }),
            PickedKind::Error => Err("The file picker could not be opened.".to_owned()),
            _ => Err("Pick a .png, .jpg or .ico image.".to_owned()),
        };
        if let Err(message) = outcome {
            scene.set_message(Some(message));
        }
    }

    /// Stars game `index` of the list, or takes its star away.
    pub(super) fn toggle_favorite(&mut self, index: usize) {
        let Some(slug) = self
            .scene()
            .and_then(|scene| scene.games().get(index))
            .map(|game| game.slug.clone())
        else {
            return;
        };
        let Some(store) = &mut self.settings else {
            self.say("Favorites cannot be kept on this device.");
            return;
        };
        let result = store.toggle_favorite(&slug);
        self.sync_favorites();
        if let Err(message) = result {
            log::warn!("{message}");
            self.say(&message);
        }
    }

    /// Marks the games the player starred on the library screen.
    pub(super) fn sync_favorites(&mut self) {
        let Some(store) = &mut self.settings else {
            return;
        };
        // A game given a name of its own keeps the star of the one it shared.
        if let Some(library) = &mut self.library {
            let mut carried = library.split_games();
            carried.retain(|(shared, own)| {
                let held = &store.settings().favorites;
                if !held.contains(shared) || held.contains(own) {
                    return true;
                }
                store
                    .toggle_favorite(own)
                    .inspect_err(|message| log::warn!("{message}"))
                    .is_ok()
            });
            if !carried.is_empty() {
                library.split_games_carried(&carried);
            }
        }
        let favorites = store.settings().favorites.clone();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_favorites(&favorites);
        }
    }

    /// Keeps the details the sheet of game `index` holds and lists the library again.
    pub(super) fn save_details(&mut self, index: usize) {
        let Some((game, form)) = self
            .scene()
            .and_then(|scene| Some((scene.games().get(index)?.clone(), scene.details_form())))
        else {
            return;
        };
        let Some(library) = &mut self.library else {
            return;
        };
        let saved = library.save_details(&game, &form);
        self.refresh_games();
        if let Err(message) = saved {
            self.say(&message);
        }
    }

    /// Shows `message` at the bottom of the library as an error.
    pub(super) fn say(&mut self, message: impl Into<String>) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_message(Some(message.into()));
        }
    }

    /// Shows `message` at the bottom of the library as good news.
    pub(super) fn tell(&mut self, message: impl Into<String>) {
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_notice(message.into());
        }
    }

    /// The rows of the settings screen, as the settings and the library's shared folder are now;
    /// `None` when the app keeps no settings. The shared folder's row is there only where the
    /// build has one.
    pub(super) fn settings_rows(&self) -> Option<Vec<crate::launcher_scene::SettingsRow>> {
        let mut rows = self.settings.as_ref().map(SettingsStore::rows)?;
        let shared = self.library.as_ref().map(|library| library.shared_folder());
        rows.extend(shared.as_ref().and_then(shared_folder_row));
        if self
            .library
            .as_ref()
            .is_some_and(|library| library.can_choose_games_dir())
        {
            let chosen = self
                .settings
                .as_ref()
                .and_then(|store| store.settings().shared_games_dir.clone());
            rows.extend(games_folder_rows(chosen));
        }
        Some(rows)
    }

    /// Tells the library screen where the games are kept, in words, and which folder is the
    /// player's own shared one: the empty hint, the Add game dialog and the question before
    /// removing a game say so.
    pub(super) fn sync_location(&mut self) {
        let Some(library) = &self.library else {
            return;
        };
        let (home, shared) = match library.shared_folder() {
            SharedFolderState::On(games) => (library.describe_location(), Some(games)),
            _ => (None, None),
        };
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_home(home);
            scene.set_shared_games_dir(shared);
        }
    }

    /// Looks at the library's shared folder again; true when it is not as it was (All files
    /// access was allowed or revoked meanwhile). The library then makes its folders; nothing is
    /// moved or deleted. The caller lists the games again.
    pub(super) fn sync_shared_folder(&mut self) -> bool {
        let Some(library) = &self.library else {
            return false;
        };
        let state = library.shared_folder();
        if state == self.shared_state {
            return false;
        }
        log::info!("shared folder: {:?} -> {state:?}", self.shared_state);
        self.shared_state = state;
        library.prepare();
        true
    }

    /// Opens the system's All files access page; the answer is read when the app is back.
    pub(super) fn allow_shared_folder(&mut self) {
        match &self.picker {
            Some(picker) => picker.open_all_files_settings(),
            None => self.say("The system's settings cannot be opened from here."),
        }
        // Whatever the player does there, the question was answered.
        self.remember_shared_folder_asked();
    }

    /// Writes down that the question about the shared folder was asked, so that it is not asked
    /// again. A failure to write is logged: the question is then asked at the next start.
    pub(super) fn remember_shared_folder_asked(&mut self) {
        let Some(store) = &mut self.settings else {
            return;
        };
        if let Err(e) = store.set_shared_folder_asked() {
            log::error!("{e}");
        }
    }

    /// Asks once, in a dialog, whether the games may live in the shared folder: only where the
    /// library has one that is off, the settings can remember the answer and the player was not
    /// asked before. Either answer is remembered; the Settings screen keeps the row.
    pub fn offer_shared_folder(&mut self) {
        let (Some(library), Some(store)) = (&self.library, &self.settings) else {
            return;
        };
        if store.shared_folder_asked() {
            return;
        }
        let SharedFolderState::Off(games) = library.shared_folder() else {
            return;
        };
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.ask_shared_folder(&games);
        }
    }

    /// Opens the settings modal over the library, the one the game has.
    pub(super) fn open_settings(&mut self) {
        if self.settings.is_none() {
            if let Mode::Launcher(scene) = &mut self.mode {
                scene.set_message(Some("Settings cannot be kept on this device.".to_owned()));
            }
            return;
        }
        let was_open = self.session.is_open();
        if !was_open {
            // The gear of the library edits the settings every game follows.
            self.game_scope = None;
            self.session.set_context(SettingsContext::System, false);
            self.adopt_stored_settings();
            self.set_library_presentation();
            self.session.toggle();
        }
        self.settings_touched(was_open);
    }

    /// Opens the settings modal over the library on the overrides of game `index`: its header
    /// names the game, and what the player changes is kept for that game alone.
    pub(super) fn open_game_settings(&mut self, index: usize) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some(game) = scene.games().get(index).cloned() else {
            return;
        };
        let file = self
            .library
            .as_ref()
            .and_then(|library| library.settings_file(&game));
        let (Some(file), Some(_)) = (file, &self.settings) else {
            scene.set_message(Some(
                "Settings cannot be kept for a game on this device.".to_owned(),
            ));
            return;
        };
        if self.session.is_open() {
            return;
        }
        self.game_scope = Some(GameScope {
            title: game.title.clone(),
            slug: game.slug.clone(),
            file,
        });
        self.session.set_context(
            SettingsContext::Game {
                title: game.title,
                game_id: game.slug,
            },
            false,
        );
        self.load_game_controls();
        self.adopt_stored_settings();
        self.set_library_presentation();
        self.session.toggle();
        self.settings_touched(false);
    }

    /// Gives the library screen the options the settings modal does not hold (the SoundFont file,
    /// the shared folder), as the settings are now.
    pub(super) fn refresh_settings(&mut self) {
        let options = self
            .settings_rows()
            .map(|rows| OptionRow::from_rows(&rows))
            .unwrap_or_default();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_options(options);
        }
    }

    /// Checks and copies the SoundFont `picked`, as the setting to be.
    pub(super) fn start_soundfont(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match picked.kind {
            PickedKind::Cancelled => return,
            PickedKind::Error => {
                scene.set_message(Some("The file picker could not be opened.".to_owned()));
                return;
            }
            PickedKind::File if is_soundfont_name(&picked.name) => {}
            _ => {
                scene.set_message(Some("Pick a .sf2 SoundFont file.".to_owned()));
                return;
            }
        }
        let Some(store) = &self.settings else {
            scene.set_message(Some("Settings cannot be kept on this device.".to_owned()));
            return;
        };
        let job = SoundFontJob::start(
            picker,
            picked,
            store.soundfonts_dir().to_path_buf(),
            store.file().to_path_buf(),
            store.settings().clone(),
        );
        scene.show_import(job.name());
        self.soundfont_job = Some(job);
    }

    /// Follows the SoundFont copy: the progress bar, then its end.
    pub(super) fn poll_soundfont(&mut self) {
        let Some(job) = &mut self.soundfont_job else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            return;
        };
        self.soundfont_job = None;
        let chosen = match &outcome {
            Ok(settings) => {
                if let Some(store) = &mut self.settings {
                    store.set(settings.clone());
                }
                self.settings
                    .as_ref()
                    .and_then(SettingsStore::chosen_soundfont)
                    .map(|chosen| chosen.name)
            }
            Err(_) => None,
        };
        self.refresh_settings();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(_) => {
                scene.set_notice(format!("Soundfont set to {}", chosen.unwrap_or_default()));
            }
            Err(SoundFontError::Cancelled) => {
                scene.set_notice("Adding the SoundFont was cancelled.".to_owned());
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// Goes back to the SoundFont the app carries.
    pub(super) fn use_builtin_soundfont(&mut self) {
        let result = match &mut self.settings {
            Some(store) => store.use_builtin(),
            None => Err("Settings cannot be kept on this device.".to_owned()),
        };
        self.refresh_settings();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match result {
            Ok(()) => scene.set_notice("Using the built-in SoundFont.".to_owned()),
            Err(why) => scene.set_message(Some(why)),
        }
    }

    /// Lists the library again, reading every game before returning: after the player changed
    /// what is in it.
    pub(super) fn refresh_games(&mut self) {
        self.forget_check();
        let (Some(library), Mode::Launcher(_)) = (&mut self.library, &self.mode) else {
            return;
        };
        let games = library.scan();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_games(games);
        }
        self.sync_favorites();
        self.sync_patches();
        self.sync_saves();
        self.sync_shortcuts();
        self.sync_location();
        self.refresh_settings();
        self.remember_games();
    }
}
