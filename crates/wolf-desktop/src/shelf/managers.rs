//! The Saves Manager and the Patch Manager of the shelf: the sheets every front end shows, over
//! the stores and jobs they share, with plain paths for what the player picks.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use wolf_host::calendar::Civil;
use wolf_host::import::{GameSource, Progress};
use wolf_host::importer::{PatchJob, patch_name_for};
use wolf_host::library::{GameLibrary, game_folder};
use wolf_host::own_saves::{OwnSaves, find_own_saves};
use wolf_host::patches::{ImportedPatch, PatchError, PatchStore};
use wolf_host::picker::{Documents, Picked, PickedKind, Picker, source_for};
use wolf_host::save_history::KeptSave;
use wolf_host::saves::{SaveError, SaveStore};
use wolf_host::saves_jobs::{
    ExportDetails, SavesExportJob, SavesImportJob, SavesPlanJob, export_file_name, files_text,
    saves_pick_name,
};
use wolf_host::sideload::GameDescriptor;
use wolf_host::{ArchiveNames, resolve_ignoring_case};
use wolf_host_ui::slint_launcher::{
    ImportShown, LauncherUiEvent, PatchData, copy_rows, restore_text,
};

use super::Shelf;
use super::actions::PickKind;
use super::folders::can_save_into;
use crate::engine::local_utc_offset as utc_offset;
use crate::launch::{self, Source};

/// The files of the computer, as the shared jobs ask for what a player picked: by path.
struct Paths;

impl Documents for Paths {
    fn list_tree(&self, tree_uri: &str) -> Result<String, String> {
        let root = Path::new(tree_uri);
        let mut lines = String::new();
        let mut folders = vec![root.to_path_buf()];
        let mut count = 0;
        while let Some(folder) = folders.pop() {
            let entries = std::fs::read_dir(&folder)
                .map_err(|error| format!("{} could not be read: {error}", folder.display()))?;
            for entry in entries.flatten() {
                // A link is left alone: it may lead anywhere, or back to where it is.
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    folders.push(entry.path());
                } else if kind.is_file() {
                    count += 1;
                    lines.push_str(&listing_line(root, &entry));
                }
            }
            if count > MAX_LISTED {
                return Err("That folder holds too many files.".to_owned());
            }
        }
        Ok(lines)
    }

    fn open_tree_document(&self, _: &str, id: &str) -> io::Result<File> {
        File::open(id)
    }

    fn open_document(&self, uri: &str) -> io::Result<File> {
        File::open(uri)
    }
}

/// The file of `entry` as [`Documents::list_tree`] lists it: its path below `root`, its whole
/// path to open it by, and its size.
fn listing_line(root: &Path, entry: &std::fs::DirEntry) -> String {
    let path = entry.path();
    let Ok(relative) = path.strip_prefix(root) else {
        return String::new();
    };
    let relative = relative.to_string_lossy().replace('\\', "/");
    let size = entry.metadata().map_or(0, |meta| meta.len());
    format!("{relative}\t{}\t{size}\n", path.display())
}

/// The most files of a picked folder that are listed before it is refused.
const MAX_LISTED: usize = 100_000;

impl Picker for Paths {
    // The dialogs are the shelf's own ([`PickKind`]): the jobs only read what was picked.
    fn pick_folder(&self) {}

    fn pick_file(&self) {}

    fn pick_soundfont(&self) {}

    fn take_picked(&self) -> Option<Picked> {
        None
    }

    fn open_output_document(&self, uri: &str) -> io::Result<File> {
        File::create(uri)
    }

    fn utc_offset_seconds(&self, unix: i64) -> i32 {
        utc_offset(unix)
    }

    fn open_source<'a>(&'a self, picked: &Picked) -> Result<Box<dyn GameSource + 'a>, String> {
        source_for(self, picked)
    }

    fn free_bytes(&self, _: &Path) -> Option<u64> {
        None
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

fn picked(path: &Path, folder: bool) -> Picked {
    Picked {
        kind: if folder {
            PickedKind::Folder
        } else {
            PickedKind::File
        },
        uri: path.to_string_lossy().into_owned(),
        name: path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
    }
}

/// The store of the saves of `game` where the player keeps them when it runs it: the `Save`
/// folder of a game folder, the saves folder of an archive. The saves an import replaces are
/// kept in a folder beside them, on the same drive.
fn store_of(
    game: &GameDescriptor,
    names: ArchiveNames<'_>,
    data_home: Option<&Path>,
) -> Option<SaveStore> {
    let backup = |saves: &Path| {
        let mut name = saves.as_os_str().to_owned();
        name.push(".backup");
        PathBuf::from(name)
    };
    match launch::resolve(Some(&game.source_path), names) {
        Source::Archive(path) => {
            let slug = GameDescriptor::slug_for(&path, true, Some(&game.title));
            let beside = path.with_extension("saves");
            let elsewhere = launch::existing_archive_save_dir(&path, &slug, data_home).is_some();
            let saves = if beside.is_dir() || (!elsewhere && can_save_into(&beside)) {
                beside
            } else {
                launch::fallback_save_dir(&path, &slug, data_home)?
            };
            Some(SaveStore::for_folder(&saves, backup(&saves)))
        }
        Source::Disk(data_dir) => {
            let folder = data_dir
                .as_deref()
                .and_then(game_folder)
                .filter(|folder| folder.is_dir())?;
            let saves =
                resolve_ignoring_case(folder, "Save").unwrap_or_else(|| folder.join("Save"));
            Some(SaveStore::for_save_folder(&saves, backup(&saves)))
        }
    }
}

fn patch_rows(store: &PatchStore, slug: &str) -> Vec<PatchData> {
    store
        .list(slug)
        .into_iter()
        .map(|entry| PatchData {
            name: entry.name,
            enabled: entry.enabled,
        })
        .collect()
}

/// What a press on a patch's row does to it.
#[derive(Debug, Clone, Copy)]
enum PatchChange {
    Toggle,
    /// Up the list, or down it.
    Move(bool),
    Remove,
}

enum Job {
    Plan(SavesPlanJob),
    Import(SavesImportJob),
    Export(SavesExportJob, PathBuf),
    Patch(PatchJob),
}

/// The saves and patches being read or copied.
#[derive(Default)]
pub(super) struct Managing {
    job: Option<Job>,
    shown: Option<ImportShown>,
    /// The earlier copies the Saves Manager lists, as it lists them.
    copies: Vec<KeptSave>,
    /// The pick the player is asked about before it replaces saves, and whose they are.
    pending: Option<(Picked, String)>,
    /// The game (its slug) the player is asked about the saves it came with.
    own: Option<(String, OwnSaves)>,
    /// The game to start once the saves it came with are in.
    start_after: Option<String>,
}

#[cfg(test)]
impl Managing {
    pub(super) fn is_idle(&self) -> bool {
        self.job.is_none()
    }
}

impl Shelf {
    /// A press of the Saves Manager, the Patch Manager or their progress bar.
    pub(super) fn manage(&mut self, event: LauncherUiEvent) {
        match event {
            LauncherUiEvent::OpenSaves(at) => self.open_saves(at),
            LauncherUiEvent::ExportSaves => self.ask_saves_export(),
            LauncherUiEvent::ImportSavesFolder => self.pick(PickKind::SavesFolder),
            LauncherUiEvent::ImportSavesFile => self.pick(PickKind::SavesFile),
            LauncherUiEvent::ConfirmSavesImport => self.start_saves_import(),
            LauncherUiEvent::DeclineSavesImport => self.decline_saves_import(),
            LauncherUiEvent::UndoSaves => self.undo_saves(),
            LauncherUiEvent::RestoreSaveCopy(at) => self.restore_save_copy(at),
            LauncherUiEvent::OpenPatches(at) => self.open_patches(at),
            LauncherUiEvent::AddPatchFolder => self.pick(PickKind::PatchFolder),
            LauncherUiEvent::AddPatchFile => self.pick(PickKind::PatchFile),
            LauncherUiEvent::TogglePatch(at) => self.change_patch(at, PatchChange::Toggle),
            LauncherUiEvent::MovePatchUp(at) => self.change_patch(at, PatchChange::Move(true)),
            LauncherUiEvent::MovePatchDown(at) => self.change_patch(at, PatchChange::Move(false)),
            LauncherUiEvent::RemovePatch(at) => self.change_patch(at, PatchChange::Remove),
            LauncherUiEvent::ResetPatches => self.reset_patches(),
            LauncherUiEvent::CancelImport => self.cancel_managing(),
            _ => {}
        }
    }

    fn tell(&mut self, text: &str) {
        self.screen.set_message(Some(text), true);
    }

    fn say(&mut self, text: &str) {
        self.screen.set_message(Some(text), false);
    }

    /// How many patches of game `slug` are on.
    pub(super) fn patches_on(&self, slug: &str) -> u32 {
        self.library.patches().map_or(0, |store| {
            u32::try_from(store.enabled_count(slug)).unwrap_or(u32::MAX)
        })
    }

    fn store_at(&self, at: usize) -> Option<(SaveStore, GameDescriptor)> {
        let game = self.games.get(at)?.clone();
        let names = ArchiveNames::of(&self.library.registry);
        let store = store_of(&game, names, launch::data_home().as_deref())?;
        Some((store, game))
    }

    /// The saves and the game the Saves Manager shows.
    fn saves_target(&self) -> Option<(SaveStore, GameDescriptor)> {
        self.store_at(self.screen.saves_game()?)
    }

    fn patch_target(&self) -> Option<(PatchStore, GameDescriptor)> {
        let game = self.games.get(self.screen.patches_game()?)?.clone();
        Some((self.library.patches()?.clone(), game))
    }

    fn open_saves(&mut self, at: usize) {
        let Some((store, game)) = self.store_at(at) else {
            self.say("The saves of this game cannot be reached: its folder was not found.");
            return;
        };
        let summary = store.summary(&game.slug).text(utc_offset(unix_now()));
        let can_undo = store.has_backup(&game.slug);
        self.screen.show_saves(at, &summary, can_undo);
        self.list_copies(&store, &game.slug);
    }

    fn list_copies(&mut self, store: &SaveStore, slug: &str) {
        self.work.managing.copies = store
            .history(slug)
            .map_or_else(Vec::new, |history| history.copies());
        let rows = copy_rows(&self.work.managing.copies, utc_offset(unix_now()));
        self.screen.set_save_copies(&rows);
    }

    /// Puts back earlier copy `at` of the list the Saves Manager shows.
    fn restore_save_copy(&mut self, at: usize) {
        let target = self.saves_target();
        let copy = self.work.managing.copies.get(at).cloned();
        let Some(((store, game), copy)) = target.zip(copy) else {
            return;
        };
        let offset = utc_offset(unix_now());
        let Some(history) = store.history(&game.slug) else {
            return;
        };
        let restored = history.at_utc_offset(offset).restore(&copy);
        self.refresh_saves();
        match restore_text(&copy, offset, restored) {
            Ok(text) => self.tell(&text),
            Err(text) => self.say(&text),
        }
    }

    /// Reads the game's saves again, for the sheet and the cards.
    fn refresh_saves(&mut self) {
        self.refresh();
        if let Some((store, game)) = self.saves_target() {
            let summary = store.summary(&game.slug).text(utc_offset(unix_now()));
            self.screen
                .update_saves(&summary, store.has_backup(&game.slug));
            self.list_copies(&store, &game.slug);
        }
    }

    fn ask_saves_export(&mut self) {
        let Some((store, game)) = self.saves_target() else {
            self.say("The saves of this game cannot be reached: its folder was not found.");
            return;
        };
        if !store.has_save_files(&game.slug) {
            self.say(&SaveError::NothingToExport.to_string());
            return;
        }
        let now = unix_now();
        let day = Civil::from_unix(now, utc_offset(now)).compact_date();
        self.pick(PickKind::SavesExport(export_file_name(&game.slug, &day)));
    }

    pub(super) fn export_saves_to(&mut self, path: &Path) {
        let Some((store, game)) = self.saves_target() else {
            self.say("The saves to export are no longer on the screen.");
            return;
        };
        let now = unix_now();
        let details = ExportDetails {
            slug: game.slug,
            title: game.title,
            date: Civil::from_unix(now, utc_offset(now)).date(),
            engine: env!("CARGO_PKG_VERSION").to_owned(),
            now,
        };
        let document = picked(path, false);
        let name = document.name.clone();
        let job = SavesExportJob::start(Arc::new(Paths), document, store, details, name);
        self.start(
            Job::Export(job, path.to_path_buf()),
            "Exporting saves".to_owned(),
        );
    }

    pub(super) fn read_saves_pick(&mut self, path: &Path, folder: bool) {
        let pick = picked(path, folder);
        let name = match saves_pick_name(&pick) {
            Ok(name) => name,
            Err(why) => {
                self.say(&why);
                return;
            }
        };
        let Some((_, game)) = self.saves_target() else {
            self.say("The saves of this game cannot be reached: its folder was not found.");
            return;
        };
        self.work.managing.pending = Some((pick.clone(), game.slug));
        let job = SavesPlanJob::start(Arc::new(Paths), pick, name.clone());
        self.start(Job::Plan(job), format!("Reading {name}"));
    }

    /// The player confirmed: restores the pick, keeping the current saves as a backup.
    /// Asks about the saves `game` came with, when nothing is kept for it and the player has not
    /// declined them before. True when the question is up, and the game waits for the answer.
    pub(super) fn ask_own_saves(&mut self, game: &GameDescriptor) -> bool {
        let names = ArchiveNames::of(&self.library.registry);
        let declined = self
            .library
            .state()
            .is_some_and(|state| state.declined_own_saves().contains(&game.slug));
        let Some(store) = store_of(game, names, launch::data_home().as_deref()) else {
            return false;
        };
        if declined || store.has_save_files(&game.slug) {
            return false;
        }
        let Some(found) = find_own_saves(game, names) else {
            return false;
        };
        self.screen.ask_own_saves(found.files);
        self.work.managing.own = Some((game.slug.clone(), found));
        true
    }

    /// "Not now": remembers it, and returns the card of the game to start.
    pub(super) fn decline_own_saves(&mut self) -> Option<usize> {
        let (slug, _) = self.work.managing.own.take()?;
        if let Some(state) = self.library.state() {
            state.decline_own_saves(&slug);
        }
        self.games.iter().position(|game| game.slug == slug)
    }

    /// Copies the saves the game came with; it starts when they are in.
    fn import_own_saves(&mut self, slug: String, found: OwnSaves) {
        let names = ArchiveNames::of(&self.library.registry);
        let target = self.games.iter().find(|game| game.slug == slug);
        let Some(store) =
            target.and_then(|game| store_of(game, names, launch::data_home().as_deref()))
        else {
            self.say("The saves of this game cannot be reached: its folder was not found.");
            return;
        };
        let name = "the game's saves".to_owned();
        let job =
            SavesImportJob::start_from(Arc::new(Paths), found.source, store, slug.clone(), name);
        self.work.managing.start_after = Some(slug);
        self.start(Job::Import(job), "Importing saves".to_owned());
    }

    fn start_saves_import(&mut self) {
        if let Some((slug, found)) = self.work.managing.own.take() {
            self.import_own_saves(slug, found);
            return;
        }
        let Some((pick, slug)) = self.work.managing.pending.take() else {
            return;
        };
        let target = self.saves_target();
        let Some((store, game)) = target.filter(|(_, game)| game.slug == slug) else {
            self.say("The saves to replace are no longer on the screen.");
            return;
        };
        let name = pick.name.clone();
        let job = SavesImportJob::start(Arc::new(Paths), pick, store, game.slug, name);
        self.start(Job::Import(job), "Restoring saves".to_owned());
    }

    fn decline_saves_import(&mut self) {
        self.work.managing.pending = None;
    }

    /// Brings back the saves the last import replaced.
    fn undo_saves(&mut self) {
        let Some((store, game)) = self.saves_target() else {
            self.say("The saves of this game cannot be reached: its folder was not found.");
            return;
        };
        let outcome = store.undo(&game.slug);
        self.refresh_saves();
        match outcome {
            Ok(files) => self.tell(&format!(
                "Your previous saves are back ({}).",
                files_text(files)
            )),
            Err(error) => self.say(&error.to_string()),
        }
    }

    fn open_patches(&mut self, at: usize) {
        let Some(game) = self.games.get(at) else {
            return;
        };
        let Some(store) = self.library.patches() else {
            return;
        };
        let rows = patch_rows(store, &game.slug);
        self.screen.show_patches(at, &rows);
    }

    /// Shows the patch rows and the cards' markers again, as the patches changed.
    fn refresh_patches(&mut self) {
        self.refresh();
        if let Some((store, game)) = self.patch_target() {
            self.screen.set_patches(&patch_rows(&store, &game.slug));
        }
    }

    fn change_patch(&mut self, at: usize, change: PatchChange) {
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
        match (done, change) {
            (Err(error), _) => self.say(&format!("The patch could not be changed: {error}")),
            (Ok(()), PatchChange::Remove) => self.tell(&format!("Removed patch {}.", entry.name)),
            (Ok(()), _) => {}
        }
    }

    /// Turns every patch of the game off.
    fn reset_patches(&mut self) {
        let Some((store, game)) = self.patch_target() else {
            return;
        };
        let done = store.reset(&game.slug);
        self.refresh_patches();
        match done {
            Ok(_) => self.tell(&format!(
                "{} is back to its original files. The patches are kept.",
                game.title
            )),
            Err(error) => self.say(&format!("The patches could not be reset: {error}")),
        }
    }

    pub(super) fn add_patch(&mut self, path: &Path, folder: bool) {
        let Some((store, game)) = self.patch_target() else {
            self.say("The patches of this game are no longer on the screen.");
            return;
        };
        let pick = picked(path, folder);
        match patch_name_for(&pick) {
            Err(why) => self.say(&why),
            Ok(name) => {
                let job = PatchJob::start(Arc::new(Paths), pick, store, game.slug, name);
                let title = format!("Adding {}", job.name());
                self.start(Job::Patch(job), title);
            }
        }
    }

    fn start(&mut self, job: Job, title: String) {
        let shown = ImportShown::starting(title);
        self.screen.set_message(None, false);
        self.screen.set_import(Some(&shown));
        self.work.managing.shown = Some(shown);
        self.work.managing.job = Some(job);
    }

    fn cancel_managing(&mut self) {
        match &self.work.managing.job {
            Some(Job::Plan(job)) => job.cancel(),
            Some(Job::Import(job)) => job.cancel(),
            Some(Job::Export(job, _)) => job.cancel(),
            Some(Job::Patch(job)) => job.cancel(),
            None => {}
        }
    }

    /// Follows the running job: its progress bar, then its end. True when the shelf changed.
    pub(super) fn poll_managing(&mut self) -> bool {
        let Some(job) = &mut self.work.managing.job else {
            return false;
        };
        let (progress, end): (Progress, Option<End>) = match job {
            Job::Plan(job) => (job.progress(), job.finished().map(End::Planned)),
            Job::Import(job) => (job.progress(), job.finished().map(End::Imported)),
            Job::Export(job, _) => (job.progress(), job.finished().map(End::Exported)),
            Job::Patch(job) => (job.progress(), job.finished().map(End::Patched)),
        };
        let Some(end) = end else {
            let Some(shown) = &mut self.work.managing.shown else {
                return false;
            };
            let changed = shown.follow(&progress);
            if changed {
                self.screen.set_import(Some(shown));
            }
            return changed;
        };
        let job = self.work.managing.job.take();
        self.work.managing.shown = None;
        self.screen.set_import(None);
        self.finish_managing(end, job);
        true
    }

    fn finish_managing(&mut self, end: End, job: Option<Job>) {
        match end {
            End::Planned(Ok(files)) => {
                if let Some((pick, _)) = &self.work.managing.pending {
                    let name = pick.name.clone();
                    self.screen.ask_import_saves(files, &name);
                }
            }
            End::Planned(Err(error)) => {
                self.work.managing.pending = None;
                match error {
                    SaveError::Cancelled => self.tell("Nothing was changed."),
                    error => self.say(&error.to_string()),
                }
            }
            End::Imported(outcome) => {
                self.refresh_saves();
                let start = self.work.managing.start_after.take();
                if outcome.is_ok()
                    && let Some(at) =
                        start.and_then(|slug| self.games.iter().position(|game| game.slug == slug))
                {
                    self.launch(at);
                    return;
                }
                match outcome {
                    Ok(done) => self.tell(&done.summary()),
                    Err(SaveError::Cancelled) => {
                        self.tell("Restoring the saves was cancelled. Nothing was changed.");
                    }
                    Err(error) => self.say(&error.to_string()),
                }
            }
            End::Exported(outcome) => {
                self.refresh_saves();
                // What is left of an export that did not finish is not a usable archive.
                if outcome.is_err()
                    && let Some(Job::Export(_, path)) = &job
                {
                    let _ = std::fs::remove_file(path);
                }
                match outcome {
                    Ok(done) => {
                        self.tell(&format!("Saves exported ({}).", files_text(done.files)));
                    }
                    Err(SaveError::Cancelled) => self.tell("Exporting the saves was cancelled."),
                    Err(error) => self.say(&error.to_string()),
                }
            }
            End::Patched(outcome) => {
                self.refresh_patches();
                match outcome {
                    Ok(added) => self.tell(&added.summary()),
                    Err(PatchError::Cancelled) => self.tell("Adding the patch was cancelled."),
                    Err(error) => self.say(&error.to_string()),
                }
            }
        }
    }
}

/// How a job ended.
enum End {
    Planned(Result<usize, SaveError>),
    Imported(Result<wolf_host::saves::ImportedSaves, SaveError>),
    Exported(Result<wolf_host::saves::ExportedSaves, SaveError>),
    Patched(Result<ImportedPatch, PatchError>),
}
