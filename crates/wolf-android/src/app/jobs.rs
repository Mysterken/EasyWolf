//! The background work the library starts: patches, saves export and import, adding, installing and
//! removing games, and the notifications that say how far each is.

/// What an import was started from: kept so that it can be started again when the player decides
/// what to do about a duplicate.
pub(super) struct ImportRequest {
    pub(super) picker: Arc<dyn Picker>,
    pub(super) picked: Picked,
    /// The archive in the library being unpacked, if it is one.
    pub(super) archive: Option<PathBuf>,
}

/// The question about a duplicate that is up: the import it stopped and what it found.
pub(super) struct PendingDuplicate {
    pub(super) request: ImportRequest,
    pub(super) found: DuplicateMatch,
}

use super::*;
/// The bytes of the image `picked` names, for an icon: at most
/// [`wolf_host::game_metadata::MAX_ICON_BYTES`] of them.
pub(super) fn read_picked_image(picker: &dyn Picker, picked: &Picked) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let unreadable =
        |error: &dyn std::fmt::Display| format!("{} could not be read: {error}", picked.name);
    let max = wolf_host::game_metadata::MAX_ICON_BYTES;
    let source = picker.open_source(picked)?;
    let reader = source.open(0).map_err(|error| unreadable(&error))?;
    let mut bytes = Vec::new();
    reader
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| unreadable(&error))?;
    if bytes.len() > max {
        return Err(format!("{} is too large for an icon.", picked.name));
    }
    Ok(bytes)
}

/// What the picker that is open is for: the answer is read accordingly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickPurpose {
    /// A game to add to the library.
    Game,
    /// A SoundFont to play MIDI music through.
    SoundFont,
    /// A patch for the game whose patches the screen shows.
    Patch,
    /// Saves to restore into the game whose saves the screen shows.
    SavesImport,
    /// An image for the icon of the game whose details sheet is open.
    Icon,
    /// The folder the games are kept in.
    GamesFolder,
}

/// The pick whose saves the player is asked about, with the game they would go to.
pub(super) struct PendingSaves {
    pub(super) picked: Picked,
    /// As the pick shows to the player.
    pub(super) name: String,
    pub(super) slug: String,
}

/// The id of the notification that follows an import.
pub(super) const NOTIFICATION_IMPORT: u32 = 1001;

/// The id of the notification that follows a removal.
pub(super) const NOTIFICATION_REMOVE: u32 = 1002;

/// The least time between two posts of one job's notification: the system's notification service
/// is a Binder call away, and a copy reports hundreds of times a second.
pub(super) const NOTIFICATION_INTERVAL: Duration = Duration::from_millis(250);

/// How often the loop wakes to follow a job while the app has no window (in the background).
pub(super) const BACKGROUND_POLL: Duration = Duration::from_millis(250);

/// What was last posted to the notification of one job, so that the next post waits for a change
/// and for [`NOTIFICATION_INTERVAL`].
#[derive(Debug, Default)]
pub(super) struct NoticeThrottle {
    pub(super) posted: Option<(Instant, String)>,
}

impl NoticeThrottle {
    /// Whether `status` is to be posted at `now`: the first one always, then only a different one
    /// and not before the interval has passed. Remembers what it allows.
    pub(super) fn allows(&mut self, now: Instant, status: &str) -> bool {
        let due = match &self.posted {
            None => true,
            Some((at, last)) => {
                last != status && now.saturating_duration_since(*at) >= NOTIFICATION_INTERVAL
            }
        };
        if due {
            self.posted = Some((now, status.to_owned()));
        }
        due
    }

    /// Forgets the job: the next one posts at once.
    pub(super) fn reset(&mut self) {
        self.posted = None;
    }
}

/// How far a job is, in whole percent: of the bytes when the total is known, else of the files.
pub(super) fn percent_of(progress: &wolf_host::import::Progress, by_bytes: bool) -> u32 {
    let (done, total) = if by_bytes && progress.bytes_total > 0 {
        (progress.bytes_done, progress.bytes_total)
    } else {
        (progress.files_done as u64, progress.files_total as u64)
    };
    if total == 0 {
        return 0;
    }
    u32::try_from((u128::from(done.min(total)) * 100 / u128::from(total)).min(100)).unwrap_or(100)
}

/// The line under the title of the notification of an import under way.
pub(super) fn import_status(progress: &wolf_host::import::Progress) -> String {
    if progress.bytes_total > 0 {
        const MB: f64 = 1024.0 * 1024.0;
        format!(
            "{}% \u{2022} {:.1} MB / {:.1} MB ({}/{} files)",
            percent_of(progress, true),
            progress.bytes_done as f64 / MB,
            progress.bytes_total as f64 / MB,
            progress.files_done,
            progress.files_total,
        )
    } else {
        format!("Extracting files ({} files)...", progress.files_done)
    }
}

/// The line under the title of the notification of a removal under way.
pub(super) fn removal_status(progress: &wolf_host::import::Progress) -> String {
    format!(
        "{}% \u{2022} Deleting files ({}/{})",
        percent_of(progress, false),
        progress.files_done,
        progress.files_total,
    )
}

/// The scan of the controls the running game reads, stepped a little each frame.
pub(super) struct ControlsScan {
    pub(super) slug: String,
    pub(super) scanner: wolf_host::game_controls::ControlsScanner,
}

/// The files the scan reads each frame: a map or two, a few milliseconds.
pub(super) const CONTROLS_SCAN_FILES_PER_FRAME: usize = 2;

/// What a patch's dialog asks of the store.
#[derive(Debug, Clone, Copy)]
pub(super) enum PatchChange {
    Toggle,
    /// One place up (true) or down.
    Move(bool),
    Remove,
}

/// The seconds since 1970-01-01 UTC now; 0 if the clock is set before that.
pub(super) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// "1 file", "12 files".
pub(super) fn files_text(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

/// The rows of the patches screen for the patches of game `slug`: the store's list, top first.
pub(super) fn patch_rows(store: &PatchStore, slug: &str) -> Vec<PatchRow> {
    store
        .list(slug)
        .into_iter()
        .map(|entry| PatchRow {
            name: entry.name,
            enabled: entry.enabled,
        })
        .collect()
}

impl MobileApp {
    /// The store of patches and the game whose patches the screen shows; `None` when the library
    /// keeps none or another screen shows.
    pub(super) fn patch_target(&self) -> Option<(PatchStore, wolf_host::sideload::GameDescriptor)> {
        let Mode::Launcher(scene) = &self.mode else {
            return None;
        };
        let game = scene.games().get(scene.patches_game()?)?.clone();
        Some((self.library.as_ref()?.patches()?.clone(), game))
    }

    /// Tells the screen whether the library keeps patches and which games have one on.
    pub(super) fn sync_patches(&mut self) {
        let store = self
            .library
            .as_ref()
            .and_then(|library| library.patches())
            .cloned();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.set_patches_available(store.is_some());
        let counts = scene
            .games()
            .iter()
            .map(|game| {
                store.as_ref().map_or(0, |store| {
                    u32::try_from(store.enabled_count(&game.slug)).unwrap_or(u32::MAX)
                })
            })
            .collect();
        scene.set_patch_counts(counts);
    }

    /// Shows the patches of game `index` of the list.
    pub(super) fn open_patches(&mut self, index: usize) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some(store) = self.library.as_ref().and_then(|library| library.patches()) else {
            return;
        };
        let Some(game) = scene.games().get(index) else {
            return;
        };
        scene.show_patches(index, patch_rows(store, &game.slug));
    }

    /// Shows the patch rows again, and the cards' markers, as the patches changed.
    pub(super) fn refresh_patches(&mut self) {
        if let Some((store, game)) = self.patch_target()
            && let Mode::Launcher(scene) = &mut self.mode
        {
            scene.set_patch_rows(patch_rows(&store, &game.slug));
        }
        self.sync_patches();
    }

    /// Carries out `change` on patch `at` of the screen.
    pub(super) fn change_patch(&mut self, at: usize, change: PatchChange) {
        let Some((store, game)) = self.patch_target() else {
            return;
        };
        let Some(entry) = store.list(&game.slug).into_iter().nth(at) else {
            self.refresh_patches();
            return;
        };
        let done = match change {
            PatchChange::Toggle => store.set_enabled(&game.slug, &entry.id, !entry.enabled),
            PatchChange::Move(up) => store.move_patch(&game.slug, &entry.id, up),
            PatchChange::Remove => store.remove(&game.slug, &entry.id),
        };
        self.refresh_patches();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match (done, change) {
            (Err(error), _) => {
                scene.set_message(Some(format!("The patch could not be changed: {error}")));
            }
            (Ok(()), PatchChange::Remove) => {
                scene.set_notice(format!("Removed patch {}.", entry.name));
            }
            (Ok(()), _) => {}
        }
    }

    /// Turns every patch of the game off.
    pub(super) fn reset_patches(&mut self) {
        let Some((store, game)) = self.patch_target() else {
            return;
        };
        let done = store.reset(&game.slug);
        self.refresh_patches();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match done {
            Ok(_) => scene.set_notice(format!(
                "{} is back to its original files. The patches are kept.",
                game.title
            )),
            Err(error) => {
                scene.set_message(Some(format!("The patches could not be reset: {error}")))
            }
        }
    }

    /// Starts copying what `picked` is as a patch of the game the screen shows.
    pub(super) fn start_patch_job(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        if picked.kind == PickedKind::Cancelled {
            return;
        }
        let target = self.patch_target();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some((store, game)) = target else {
            scene.set_message(Some("The app cannot keep patches here.".to_owned()));
            return;
        };
        match patch_name_for(&picked) {
            Err(why) => scene.set_message(Some(why)),
            Ok(name) => {
                let job = PatchJob::start(picker, picked, store, game.slug, name);
                scene.show_import(job.name());
                self.patch_job = Some(job);
            }
        }
    }

    /// Follows the patch import: the progress bar, then its end, which shows the patches again.
    pub(super) fn poll_patch_job(&mut self) {
        let Some(job) = &mut self.patch_job else {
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
        self.patch_job = None;
        self.refresh_patches();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(added) => scene.set_notice(added.summary()),
            Err(PatchError::Cancelled) => {
                scene.set_notice("Adding the patch was cancelled.".to_owned());
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    // ----- saves -----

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
            summary: store.summary(slug).text(offset),
            can_undo: store.has_backup(slug),
        }
    }

    /// Shows the Saves screen of game `index` of the list.
    pub(super) fn open_saves(&mut self, index: usize) {
        let Some(store) = self.library.as_ref().and_then(|library| library.saves()) else {
            self.say("The app cannot keep saves here.");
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
        if let Some((store, game)) = self.saves_target() {
            let view = self.saves_view(&store, &game.slug);
            if let Mode::Launcher(scene) = &mut self.mode {
                scene.set_saves_view(view);
            }
        }
    }

    /// Opens the save-to dialog for an export of the saves the screen shows.
    pub(super) fn ask_saves_export(&mut self) {
        let Some((store, game)) = self.saves_target() else {
            self.say("The app cannot keep saves here.");
            return;
        };
        let Some(picker) = self.picker.clone() else {
            self.say("Exporting saves is not possible here.");
            return;
        };
        if store.summary(&game.slug).files == 0 {
            self.say(SaveError::NothingToExport.to_string());
            return;
        }
        let now = unix_now();
        let day = Civil::from_unix(now, picker.utc_offset_seconds(now)).compact_date();
        picker.create_zip(&export_file_name(&game.slug, &day));
        self.awaiting_create = Some(game.slug);
    }

    /// Takes the save-to dialog's answer when it has come: a document to write the export to. A
    /// dialog the player backed out of changes nothing and says nothing.
    pub(super) fn poll_created(&mut self) {
        let Some(slug) = self.awaiting_create.clone() else {
            return;
        };
        let Some(picker) = self.picker.clone() else {
            self.awaiting_create = None;
            return;
        };
        let Some(created) = picker.take_created() else {
            return;
        };
        self.awaiting_create = None;
        match created.kind {
            PickedKind::Cancelled => {}
            PickedKind::File => self.start_saves_export(picker, created, &slug),
            _ => self.say("The file to export to could not be created."),
        }
    }

    /// Starts writing the saves of game `slug` into the document `created`.
    pub(super) fn start_saves_export(
        &mut self,
        picker: Arc<dyn Picker>,
        created: Picked,
        slug: &str,
    ) {
        let target = self.saves_target();
        let Some((store, game)) = target.filter(|(_, game)| game.slug == slug) else {
            self.say("The saves to export are no longer on the screen.");
            return;
        };
        let now = unix_now();
        let date = Civil::from_unix(now, picker.utc_offset_seconds(now)).date();
        let details = ExportDetails {
            slug: game.slug,
            title: game.title,
            date,
            engine: env!("CARGO_PKG_VERSION").to_owned(),
            now,
        };
        let name = if created.name.is_empty() {
            "the file".to_owned()
        } else {
            created.name.clone()
        };
        let job = SavesExportJob::start(picker, created, store, details, name);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_task("Exporting saves".to_owned());
        }
        self.saves_export = Some(job);
    }

    /// Follows the export: the progress bar, then its end.
    pub(super) fn poll_saves_export(&mut self) {
        let Some(job) = &mut self.saves_export else {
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
        self.saves_export = None;
        self.refresh_saves();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(done) => scene.set_notice(format!("Saves exported ({}).", files_text(done.files))),
            Err(SaveError::Cancelled) => {
                scene.set_notice("Exporting the saves was cancelled.".to_owned());
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// Opens the picker on saves to restore into the game the screen shows.
    pub(super) fn ask_saves_import(&mut self, folder: bool) {
        if self.saves_target().is_none() {
            self.say("The app cannot keep saves here.");
            return;
        }
        let Some(picker) = &self.picker else {
            self.say("Importing saves is not possible here.");
            return;
        };
        if folder {
            picker.pick_folder();
        } else {
            picker.pick_file();
        }
        self.awaiting_pick = Some(PickPurpose::SavesImport);
    }

    /// Starts reading what `picked` holds, to ask whether to replace the saves with it.
    pub(super) fn start_saves_plan(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        if picked.kind == PickedKind::Cancelled {
            return;
        }
        let name = match saves_pick_name(&picked) {
            Ok(name) => name,
            Err(why) => {
                self.say(why);
                return;
            }
        };
        let Some((_, game)) = self.saves_target() else {
            self.say("The app cannot keep saves here.");
            return;
        };
        let job = SavesPlanJob::start(picker, picked.clone(), name.clone());
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_task(format!("Reading {name}"));
        }
        self.saves_pending = Some(PendingSaves {
            picked,
            name,
            slug: game.slug,
        });
        self.saves_plan = Some(job);
    }

    /// Follows the reading of the pick; at its end the player is asked, or told what is wrong.
    pub(super) fn poll_saves_plan(&mut self) {
        let Some(job) = &mut self.saves_plan else {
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
        self.saves_plan = None;
        let name = self
            .saves_pending
            .as_ref()
            .map(|pending| pending.name.clone());
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match (outcome, name) {
            (Ok(files), Some(name)) => scene.ask_import_saves(files, &name),
            (Err(SaveError::Cancelled), _) => {
                self.saves_pending = None;
                scene.set_notice("Nothing was changed.".to_owned());
            }
            (Err(error), _) => {
                self.saves_pending = None;
                scene.set_message(Some(error.to_string()));
            }
            (Ok(_), None) => {}
        }
    }

    /// The player confirmed: restores the pick, keeping the current saves as a backup.
    pub(super) fn start_saves_import(&mut self) {
        let Some(pending) = self.saves_pending.take() else {
            return;
        };
        let Some(picker) = self.picker.clone() else {
            return;
        };
        let target = self.saves_target();
        let Some((store, game)) = target.filter(|(_, game)| game.slug == pending.slug) else {
            self.say("The saves to replace are no longer on the screen.");
            return;
        };
        let job = SavesImportJob::start(picker, pending.picked, store, game.slug, pending.name);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.show_task("Restoring saves".to_owned());
        }
        self.saves_import = Some(job);
    }

    /// Follows the restoring of the saves: the progress bar, then its end.
    pub(super) fn poll_saves_import(&mut self) {
        let Some(job) = &mut self.saves_import else {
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
        self.saves_import = None;
        self.refresh_saves();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(done) => scene.set_notice(done.summary()),
            Err(SaveError::Cancelled) => scene
                .set_notice("Restoring the saves was cancelled. Nothing was changed.".to_owned()),
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// Brings back the saves the last import replaced.
    pub(super) fn undo_saves(&mut self) {
        let Some((store, game)) = self.saves_target() else {
            self.say("The app cannot keep saves here.");
            return;
        };
        let outcome = store.undo(&game.slug);
        self.refresh_saves();
        match outcome {
            Ok(files) => self.tell(format!(
                "Your previous saves are back ({}).",
                files_text(files)
            )),
            Err(error) => self.say(error.to_string()),
        }
    }

    pub(super) fn start_import(&mut self, picker: Arc<dyn Picker>, picked: Picked) {
        self.pending_archive_cleanup = None;
        self.begin_import(picker, picked);
    }

    /// Unpacks the hand-placed `.7z` / `.rar` card `index` of the list into the library, with the
    /// progress bar of any import. When it is done the player is asked whether to delete the
    /// archive ([`MobileApp::poll_import`]).
    pub(super) fn install_game(&mut self, index: usize) {
        if self.modal_job_running() {
            return;
        }
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some(game) = scene.games().get(index).cloned() else {
            return;
        };
        if !game.is_installable {
            return;
        }
        let Some(picker) = self.picker.clone() else {
            scene.set_message(Some("Installing games is not possible here.".to_owned()));
            return;
        };
        let name = game
            .source_path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let picked = Picked {
            kind: PickedKind::File,
            uri: game.source_path.to_string_lossy().into_owned(),
            name,
        };
        self.pending_archive_cleanup = None;
        // The archive lying in the library is the game being unpacked, not a copy of it.
        let placement = Placement {
            source_archive: Some(game.source_path.clone()),
            ..Placement::default()
        };
        if self.begin_import_placed(picker, picked, placement) {
            self.pending_archive_cleanup = Some(game.source_path);
        }
    }

    /// Unpacks the `.zip` game `index` of the list in place: into a folder of the library that
    /// keeps the game's slug, so that its saves, patches, settings, favorite mark, details and
    /// "new" mark stay with it. When it is done the player is asked whether to delete the `.zip`.
    pub(super) fn extract_game(&mut self, index: usize) {
        if self.modal_job_running() {
            return;
        }
        let dest = self
            .library
            .as_ref()
            .and_then(|library| library.import_dir());
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let Some(game) = scene.games().get(index).cloned() else {
            return;
        };
        let is_zip = game
            .source_path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
        if !game.is_archive || game.is_installable || !is_zip {
            return;
        }
        let (Some(picker), Some(dest)) = (self.picker.clone(), dest) else {
            scene.set_message(Some("Extracting games is not possible here.".to_owned()));
            return;
        };
        if dest.join(&game.slug).exists() {
            scene.set_message(Some(format!(
                "A folder named '{}' is in the library already. Remove it first.",
                game.slug
            )));
            return;
        }
        let name = game
            .source_path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let picked = Picked {
            kind: PickedKind::File,
            uri: game.source_path.to_string_lossy().into_owned(),
            name,
        };
        self.pending_archive_cleanup = None;
        let placement = Placement {
            source_archive: Some(game.source_path.clone()),
            target_slug_override: Some(game.slug.clone()),
            ..Placement::default()
        };
        if self.begin_import_placed(picker, picked, placement) {
            self.pending_archive_cleanup = Some(game.source_path);
            self.pending_extract_preserve_new = Some(game.slug);
        }
    }

    /// Deletes the archive the player was asked about, through the library, which refuses
    /// anything but a `.zip`, `.7z` or `.rar` file in its games folder; the unpacked game stays.
    pub(super) fn delete_archive(&mut self) {
        let Some(archive) = self.pending_archive_cleanup.take() else {
            return;
        };
        let result = match &mut self.library {
            Some(library) => library.delete_archive_file(&archive),
            None => Err("This archive cannot be deleted.".to_owned()),
        };
        self.refresh_games();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match result {
            Ok(()) => scene.set_notice("Deleted the original archive.".to_owned()),
            Err(why) => scene.set_message(Some(why)),
        }
    }

    /// Starts the import of `picked`; whether it started.
    pub(super) fn begin_import(&mut self, picker: Arc<dyn Picker>, picked: Picked) -> bool {
        self.begin_import_placed(picker, picked, Placement::default())
    }

    /// [`Self::begin_import`] with a [`Placement`]; the games of the library are added to it, to
    /// tell a game that is in the library already.
    pub(super) fn begin_import_placed(
        &mut self,
        picker: Arc<dyn Picker>,
        picked: Picked,
        mut placement: Placement,
    ) -> bool {
        let dest = self
            .library
            .as_ref()
            .and_then(|library| library.import_dir());
        placement.registry = self
            .library
            .as_ref()
            .and_then(|library| library.registry_seed());
        let Mode::Launcher(scene) = &mut self.mode else {
            return false;
        };
        if picked.kind == PickedKind::Cancelled {
            return false;
        }
        let Some(dest) = dest else {
            scene.set_message(Some("The app has no folder to keep games in.".to_owned()));
            return false;
        };
        match plan_for(&picked, &dest) {
            Err(why) => {
                scene.set_message(Some(why));
                false
            }
            Ok(plan) => {
                if placement.target_slug_override.is_none() {
                    placement.existing = scene
                        .games()
                        .iter()
                        .map(ExistingGame::from_descriptor)
                        .collect();
                }
                self.import_request = Some(ImportRequest {
                    picker: picker.clone(),
                    picked: picked.clone(),
                    archive: placement.source_archive.clone(),
                });
                self.import_replacing = matches!(placement.choice, DuplicateChoice::Replace(_));
                let job = ImportJob::start_placed(picker.clone(), picked, dest, plan, placement);
                scene.show_import(job.name());
                let title = format!("Importing {}...", job.name());
                self.import = Some(job);
                self.import_notice.reset();
                // A notice of an earlier import is replaced by this one's.
                self.pending_clear_import_on_launcher = false;
                picker.ensure_notification_permission();
                picker.show_job_notification(
                    NOTIFICATION_IMPORT,
                    &title,
                    "Starting...",
                    0,
                    0,
                    true,
                );
                self.sync_wake_lock();
                true
            }
        }
    }

    /// Follows the import: the progress bar, then its end, which rescans the library.
    pub(super) fn poll_import(&mut self) {
        let Some(job) = &mut self.import else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        let name = job.name().to_owned();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            self.show_import_progress(&progress, &name);
            return;
        };
        self.import = None;
        self.sync_wake_lock();
        if let Some(library) = &self.library {
            library.hide_from_media_scanner();
        }
        let request = self.import_request.take();
        let replacing = std::mem::take(&mut self.import_replacing);
        let extracted = self.pending_extract_preserve_new.take();
        let archive = self.pending_archive_cleanup.take();
        // A game that is in the library already: nothing was written. The progress notification
        // goes, and the player is asked what to do.
        if let Err(ImportError::Duplicate(found)) = &outcome {
            self.hold_duplicate(found, request, archive);
            return;
        }
        self.refresh_games();
        let added = self.added_game(&outcome);
        let title = match (&outcome, &added) {
            (_, Some((_, title))) => title.clone(),
            (Ok(path), None) => path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            (Err(_), None) => name.clone(),
        };
        // A game the import added is new until it is played: a game that was only unpacked in
        // place or replaced keeps the mark it had.
        let slug = added.map(|(slug, _)| slug);
        if outcome.is_ok() && !replacing && extracted.is_none() {
            self.mark_new_game(slug.as_deref());
        }
        let verb = if extracted.is_some() {
            "Extracted"
        } else if replacing {
            "Updated"
        } else {
            "Added"
        };
        let (done_title, done_status) = match &outcome {
            Ok(_) => ("Import complete".to_owned(), format!("{verb} {title}")),
            Err(ImportError::Cancelled) => (
                "Import cancelled".to_owned(),
                format!("{name} import cancelled"),
            ),
            Err(error) => ("Import failed".to_owned(), error.to_string()),
        };
        self.notify_import_end((&done_title, &done_status), outcome.is_ok(), slug);
        self.show_import_end(outcome, &format!("{verb} {title}"), (&title, archive));
    }

    /// The import's progress notification, as often as the notice allows.
    fn show_import_progress(&mut self, progress: &wolf_host::import::Progress, name: &str) {
        let status = import_status(progress);
        if self.import_notice.allows(Instant::now(), &status)
            && let Some(picker) = &self.picker
        {
            let max = if progress.bytes_total > 0 || progress.files_total > 0 {
                100
            } else {
                0
            };
            let percent = percent_of(progress, true);
            picker.show_job_notification(
                NOTIFICATION_IMPORT,
                &format!("Importing {name}..."),
                &status,
                percent,
                max,
                true,
            );
        }
    }

    /// A game that is in the library already: the progress notification goes, the player is
    /// asked what to do, and the import waits for the answer.
    fn hold_duplicate(
        &mut self,
        found: &DuplicateMatch,
        request: Option<ImportRequest>,
        archive: Option<std::path::PathBuf>,
    ) {
        self.cancel_notification(NOTIFICATION_IMPORT);
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.end_import();
            scene.ask_duplicate(found);
        }
        if let Some(mut request) = request {
            request.archive = archive;
            self.pending_duplicate = Some(PendingDuplicate {
                request,
                found: found.clone(),
            });
        }
    }

    /// The game the import added, as the library lists it now: its slug and title.
    fn added_game(
        &self,
        outcome: &Result<std::path::PathBuf, ImportError>,
    ) -> Option<(String, String)> {
        let Ok(path) = outcome else {
            return None;
        };
        self.scene().and_then(|scene| {
            scene
                .games()
                .iter()
                .find(|game| game.source_path == *path)
                .map(|game| (game.slug.clone(), game.title.clone()))
        })
    }

    /// Marks the game `slug` new in the library state and on the launcher.
    fn mark_new_game(&mut self, slug: Option<&str>) {
        if let (Some(slug), Some(state)) = (slug, self.library_state()) {
            state.mark_new(slug);
            if let Mode::Launcher(scene) = &mut self.mode {
                scene.set_game_new(slug, true);
            }
        }
    }

    /// The import's end notification: dismissible, whatever came of it; a cancelled import
    /// leaves a note too. While the player is looking at the library there is nothing to say
    /// twice: the notification goes. A success's notification (and the icon's badge with it)
    /// stays until the game `slug` is started or removed.
    fn notify_import_end(&mut self, (title, status): (&str, &str), ok: bool, slug: Option<String>) {
        if self.launcher_watched() {
            self.cancel_notification(NOTIFICATION_IMPORT);
            self.notification_import_slug = None;
            return;
        }
        if let Some(picker) = &self.picker {
            picker.show_job_notification(NOTIFICATION_IMPORT, title, status, 0, 0, false);
        }
        if ok {
            let still_new = slug.as_ref().is_some_and(|slug| {
                self.library_state()
                    .is_some_and(|state| state.new_slugs().contains(slug))
            });
            self.notification_import_slug = slug.filter(|_| still_new);
            self.pending_clear_import_on_launcher = false;
        } else {
            self.pending_clear_import_on_launcher = true;
        }
    }

    /// The import's end on the launcher: the notice of a success (`done`), and the question
    /// about the archive a game was unpacked from, which only takes room now; the note of a
    /// cancel; the message of a failure.
    fn show_import_end(
        &mut self,
        outcome: Result<std::path::PathBuf, ImportError>,
        done: &str,
        (title, archive): (&str, Option<std::path::PathBuf>),
    ) {
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        scene.end_import();
        match outcome {
            Ok(_) => {
                scene.set_notice(done.to_owned());
                if let Some(archive) = archive {
                    let zip = archive
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"));
                    if zip {
                        scene.ask_delete_zip(title, &archive);
                    } else {
                        scene.ask_delete_archive(title, &archive);
                    }
                    self.pending_archive_cleanup = Some(archive);
                }
            }
            Err(ImportError::Cancelled) => {
                scene.set_notice("Adding the game was cancelled.".to_owned());
            }
            Err(error) => scene.set_message(Some(error.to_string())),
        }
    }

    /// The player answered the question about a game that is in the library already.
    pub(super) fn answer_duplicate(&mut self, event: LauncherEvent) {
        let Some(pending) = self.pending_duplicate.take() else {
            return;
        };
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.close_duplicate();
        }
        let choice = match event {
            LauncherEvent::DuplicateKeepBoth => DuplicateChoice::KeepBoth,
            LauncherEvent::DuplicateReplace => {
                DuplicateChoice::Replace(pending.found.existing_slug.clone())
            }
            _ => {
                self.tell("Nothing was added.");
                return;
            }
        };
        let ImportRequest {
            picker,
            picked,
            archive,
        } = pending.request;
        let placement = Placement {
            source_archive: archive.clone(),
            choice,
            ..Placement::default()
        };
        self.pending_archive_cleanup = None;
        if self.begin_import_placed(picker, picked, placement) {
            self.pending_archive_cleanup = archive;
        }
    }

    /// The library's memory of which games are new and when each was played, if it keeps one.
    pub(super) fn library_state(&self) -> Option<wolf_host::library::LibraryState> {
        self.library.as_ref()?.state()
    }

    /// Whether the player is looking at the library now: the window has the focus and shows it.
    pub(super) fn launcher_watched(&self) -> bool {
        self.window_focused && matches!(self.mode, Mode::Launcher(_))
    }

    /// Takes the notification `id` off the notification shade.
    pub(super) fn cancel_notification(&self, id: u32) {
        if let Some(picker) = &self.picker {
            picker.cancel_job_notification(id);
        }
    }

    /// The library is in front of the player: the notifications of an import that failed and of a
    /// removal that ended while the app was away have been seen, and go.
    pub(super) fn clear_seen_notifications(&mut self) {
        if !self.launcher_watched() {
            return;
        }
        if std::mem::take(&mut self.pending_clear_import_on_launcher) {
            self.cancel_notification(NOTIFICATION_IMPORT);
        }
        if std::mem::take(&mut self.pending_clear_remove_on_launcher) {
            self.cancel_notification(NOTIFICATION_REMOVE);
        }
    }

    /// The game `slug` was started: it is no longer new, it was played now, and the notification
    /// that said it was added goes.
    pub(super) fn note_launched(&mut self, slug: &str) {
        if let Some(state) = self.library_state() {
            state.clear_new(slug);
            state.record_played_now(slug);
        }
        self.forget_import_notification(slug);
    }

    /// Takes the notification of an import away when it was about the game `slug`.
    fn forget_import_notification(&mut self, slug: &str) {
        if self.notification_import_slug.as_deref() == Some(slug) {
            self.notification_import_slug = None;
            self.cancel_notification(NOTIFICATION_IMPORT);
        }
    }

    /// Whether `event` starts work that would run beside the background work now running (or
    /// changes the files it works on): the player is asked to wait, and nothing starts.
    pub(super) fn refuse_while_busy(&mut self, event: LauncherEvent) -> bool {
        use LauncherEvent as E;
        let blocked = matches!(
            event,
            E::Launch(_)
                | E::InstallGame(_)
                | E::ExtractGame(_)
                | E::ImportSavesFolder
                | E::ImportSavesFile
                | E::AddPatchFolder
                | E::AddPatchFile
                | E::Remove(_)
                | E::PickFolder
                | E::PickFile
                | E::ChangeSharedFolder
                | E::UseDefaultGamesFolder
        );
        if blocked && self.modal_job_running() {
            self.say("Wait for the current task to finish before launching or modifying files.");
            return true;
        }
        // A game being removed cannot be starred or edited.
        if let E::ToggleFavorite(at) | E::SaveDetails(at) = event
            && let Some(removing) = &self.active_remove_slug
            && self
                .scene()
                .and_then(|scene| scene.games().get(at))
                .is_some_and(|game| game.slug == *removing)
        {
            self.say("This game is being removed.");
            return true;
        }
        false
    }

    /// True while background work that takes over the library screen runs (a game being read, an
    /// import, a removal, a patch, a restore of saves, a SoundFont): a tap on a game waits for it.
    pub(super) fn modal_job_running(&self) -> bool {
        self.start_job.is_some()
            || self.import.is_some()
            || self.remove_job.is_some()
            || self.patch_job.is_some()
            || self.saves_import.is_some()
            || self.soundfont_job.is_some()
    }

    /// Follows the game being read: when it is, puts it together and begins it; when it cannot be
    /// read, the library stays up with the reason.
    pub(super) fn poll_start(&mut self) {
        let Some(start) = &mut self.start_job else {
            return;
        };
        let Some(outcome) = start.job.finished() else {
            return;
        };
        let Some(StartGameJob {
            game, scope, known, ..
        }) = self.start_job.take()
        else {
            return;
        };
        self.sync_wake_lock();
        let result = match (outcome, &mut self.library) {
            (Ok(prepared), Some(library)) => library.finish_start(&game, prepared),
            (Ok(_), None) => Err("The game library is gone.".to_owned()),
            (Err(message), _) => Err(message),
        };
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.end_import();
        }
        match result {
            Ok((session, scan_files)) => {
                self.note_launched(&game.slug);
                self.begin(session, scope);
                self.begin_controls(&game.slug, known, scan_files);
            }
            Err(message) => {
                if let Mode::Launcher(scene) = &mut self.mode {
                    scene.set_message(Some(format!("{}: {message}", game.title)));
                }
            }
        }
        self.sync_orientation();
    }

    /// Deletes game `index` of the list from the library; its saves stay. A library that can
    /// delete in the background does so with a progress bar and no Cancel button; the others
    /// delete before the call returns.
    pub(super) fn remove_game(&mut self, index: usize) {
        if self.remove_job.is_some() || self.start_job.is_some() {
            return;
        }
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        let (Some(game), Some(library)) = (scene.games().get(index).cloned(), &mut self.library)
        else {
            return;
        };
        match library.removal(&game) {
            Some(Ok(job)) => {
                scene.show_removal(job.name());
                let title = format!("Removing {}...", job.name());
                self.active_remove_slug = Some(game.slug.clone());
                self.remove_job = Some(job);
                self.remove_notice.reset();
                if let Some(picker) = &self.picker {
                    picker.ensure_notification_permission();
                    picker.show_job_notification(
                        NOTIFICATION_REMOVE,
                        &title,
                        "Starting...",
                        0,
                        0,
                        true,
                    );
                }
                self.sync_wake_lock();
            }
            Some(Err(why)) => scene.set_message(Some(why)),
            None => {
                let removed = library.remove(&game);
                self.finish_removal(&game.title, &game.slug, removed);
            }
        }
    }

    /// Holds the wake lock while an import or a removal runs and lets it go when the last one
    /// ends, so that a copy goes on with the screen off.
    pub(super) fn sync_wake_lock(&mut self) {
        let wanted = self.import.is_some() || self.remove_job.is_some() || self.start_job.is_some();
        if wanted == self.wake_lock_held {
            return;
        }
        self.wake_lock_held = wanted;
        if let Some(picker) = &self.picker {
            if wanted {
                picker.acquire_wake_lock();
            } else {
                picker.release_wake_lock();
            }
        }
    }

    /// What the loop does with no window (the app is in the background): follows a running import
    /// or removal, so that its notification moves and its end is noticed, and wakes again soon
    /// while one runs. Otherwise it waits for the window to come back.
    pub(super) fn background_flow(&mut self) -> ControlFlow {
        if self.import.is_some() || self.remove_job.is_some() || self.start_job.is_some() {
            self.poll_start();
            self.poll_import();
            self.poll_remove();
        }
        if self.import.is_some() || self.remove_job.is_some() || self.start_job.is_some() {
            ControlFlow::WaitUntil(Instant::now() + BACKGROUND_POLL)
        } else {
            ControlFlow::Wait
        }
    }

    /// Follows the removal: the progress bar, then its end, which rescans the library.
    pub(super) fn poll_remove(&mut self) {
        let Some(job) = &mut self.remove_job else {
            return;
        };
        let progress = job.progress();
        let outcome = job.finished();
        let title = job.name().to_owned();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.set_import_progress(progress);
        }
        let Some(outcome) = outcome else {
            let status = removal_status(&progress);
            if self.remove_notice.allows(Instant::now(), &status)
                && let Some(picker) = &self.picker
            {
                let max = if progress.files_total > 0 { 100 } else { 0 };
                picker.show_job_notification(
                    NOTIFICATION_REMOVE,
                    &format!("Removing {title}..."),
                    &status,
                    percent_of(&progress, false),
                    max,
                    true,
                );
            }
            return;
        };
        self.remove_job = None;
        self.sync_wake_lock();
        if let Mode::Launcher(scene) = &mut self.mode {
            scene.end_import();
        }
        // While the player is looking at the library the result is on its screen: the
        // notification goes. Otherwise it stays until the library is back in front of them.
        if self.launcher_watched() {
            self.cancel_notification(NOTIFICATION_REMOVE);
        } else {
            if let Some(picker) = &self.picker {
                let (done_title, done_status) = match &outcome {
                    Ok(()) => (
                        "Removal complete".to_owned(),
                        format!("Removed {title}. Saves preserved."),
                    ),
                    Err(why) => ("Removal failed".to_owned(), why.clone()),
                };
                picker.show_job_notification(
                    NOTIFICATION_REMOVE,
                    &done_title,
                    &done_status,
                    0,
                    0,
                    false,
                );
            }
            self.pending_clear_remove_on_launcher = true;
        }
        let slug = self.active_remove_slug.take().unwrap_or_default();
        self.finish_removal(&title, &slug, outcome);
    }

    /// Lists the library again after the removal of `title` and says how it went.
    pub(super) fn finish_removal(&mut self, title: &str, slug: &str, removed: Result<(), String>) {
        if removed.is_ok() && !slug.is_empty() {
            // A removed game is neither new nor recent; its notification has nothing to open.
            if let Some(state) = self.library_state() {
                state.forget(slug);
            }
            self.forget_import_notification(slug);
        }
        self.refresh_games();
        let Mode::Launcher(scene) = &mut self.mode else {
            return;
        };
        match removed {
            Ok(()) => scene.set_notice(format!("Removed {title}. Its saves are kept.")),
            Err(why) => scene.set_message(Some(why)),
        }
    }
}
