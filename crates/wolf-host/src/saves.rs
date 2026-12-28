//! Taking a game's saves out of the app and bringing them in: the pure, platform-free part of the
//! Saves screen.
//!
//! A [`SaveStore`] keeps the saves of every game below one folder, `<root>/<slug>/` (the folder
//! the game reads and writes: `Save/SaveData01.sav`, `Save/AutoSave.sav`, `Save/System.sav` and
//! whatever a command 122 wrote), and the one backup an import makes below another,
//! `<backup root>/<slug>/`. It knows nothing of Android: the front end picks the two roots and
//! supplies the picked files as a [`GameSource`] and the place to write as a [`Write`].
//!
//! - **Export** ([`SaveStore::export`]) writes the game's whole save folder as a `.zip`, its
//!   relative layout kept, with a marker file ([`MARKER_FILE`], [`SaveMarker`]) at the root. The
//!   archive is streamed to the writer.
//! - **Import** ([`SaveStore::import`]) reads a picked folder or `.zip`. What it takes is decided
//!   by [`save_plan`]: with the marker every file, without it (a Windows game's folder or archive)
//!   only the `Save` folder, found at any depth up to [`MAX_SAVE_DEPTH`], or a bare pile of `.sav`
//!   files, put in `Save/`. The files are staged in a hidden folder, merged with the current
//!   saves in a second one, and swapped in with renames, the current folder becoming the backup;
//!   a pick that is refused, cancelled or fails leaves the saves as they were.
//! - **Undo** ([`SaveStore::undo`]) swaps the backup back in.
//!
//! Names are guarded as the game and patch imports guard theirs ([`normalize_path`], the zip-slip
//! check): nothing leaves the save folder.

#[cfg(not(target_arch = "wasm32"))]
use crate::save_history::{CurrentSave, SaveHistory};
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use crate::calendar::Civil;
use crate::import::{
    GameSource, ImportError, ImportOptions, MAX_ENTRIES, Progress, SourceEntry, copy_into,
    size_text,
};
use crate::patches::escapes;
use crate::settings::{is_plain_file_name, is_temporary_name};
use crate::sideload::normalize_path;
use crate::zip_writer::ZipWriter;

/// The file at the root of an export that says whose saves they are. An import that finds it
/// restores every file of the pick.
pub const MARKER_FILE: &str = "easywolf-saves.txt";

/// The version of the marker's layout this build writes and reads.
pub const MARKER_FORMAT: u32 = 1;

/// The most files an import restores: a bigger pick is not a set of saves.
pub const MAX_RESTORE_FILES: usize = 2000;

/// The most bytes (unpacked) an import restores.
pub const MAX_RESTORE_BYTES: u64 = 256 * 1024 * 1024;

/// How deep a `Save` folder may be in a pick: `Save/`, `Game/Save/` and `Pack/Game/Save/`.
pub const MAX_SAVE_DEPTH: usize = 3;

/// The folder Game.exe keeps its saves in, and that a pick without the marker is read for.
const SAVE_FOLDER: &str = "Save";

/// The extension of a save file.
const SAVE_EXTENSION: &str = "sav";

/// The file of what the game keeps across saves, in any letter case.
pub(crate) const SYSTEM_FILE: &str = "System.sav";

/// How much of the marker is read.
const MARKER_READ_LIMIT: u64 = 8 * 1024;

/// `bytes` as "256 MiB", for a limit.
fn mebibytes(bytes: u64) -> String {
    format!("{} MiB", bytes / (1024 * 1024))
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

// ----- errors -----

/// Why saves were not exported, imported or brought back. `Display` is for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// The pick holds nothing to restore.
    NoSaves,
    /// A file name points outside the save folder (`../x`, `/x`, `C:/x`).
    UnsafeName(String),
    /// More files to restore than [`MAX_RESTORE_FILES`], or a listing past [`MAX_ENTRIES`].
    TooManyFiles {
        /// Files found.
        found: usize,
        /// The most files allowed.
        limit: usize,
    },
    /// More bytes to restore than [`MAX_RESTORE_BYTES`].
    TooLarge,
    /// The pick holds several `Save` folders and there is no telling which is the game's.
    ManySaveFolders,
    /// The marker is of a layout a newer version wrote.
    NewerFormat(u32),
    /// The device has too little room.
    NoSpace {
        /// Bytes the restore needs.
        needed: u64,
        /// Bytes the device has free.
        free: u64,
    },
    /// There is no import to undo.
    NoBackup,
    /// The game has no saves to write out.
    NothingToExport,
    /// The player cancelled.
    Cancelled,
    /// Writing the export failed.
    ExportFailed(String),
    /// The source or the storage failed.
    Failed(String),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSaves => f.write_str("There are no saves in it."),
            Self::UnsafeName(name) => write!(
                f,
                "The saves were refused: \"{name}\" points outside the save folder. Nothing was changed."
            ),
            Self::TooManyFiles { found, .. } if *found > MAX_ENTRIES => write!(
                f,
                "That holds more than {MAX_ENTRIES} files. Pick the saves' own folder or .zip."
            ),
            Self::TooManyFiles { limit, .. } => write!(
                f,
                "That holds more than {limit} files of saves. It does not look like a set of saves."
            ),
            Self::TooLarge => write!(
                f,
                "Those saves are larger than {}. It does not look like a set of saves.",
                mebibytes(MAX_RESTORE_BYTES)
            ),
            Self::ManySaveFolders => f.write_str(
                "There is more than one Save folder in it. Pick the game's own folder or .zip.",
            ),
            Self::NewerFormat(format) => write!(
                f,
                "These saves were exported by a newer version of the app (format {format}). Update the app to bring them in."
            ),
            Self::NoSpace { needed, free } => write!(
                f,
                "Not enough free space: the saves need {} and {} is free.",
                size_text(*needed),
                size_text(*free)
            ),
            Self::NoBackup => f.write_str("There is no import to undo."),
            Self::NothingToExport => f.write_str("There are no saves to export yet."),
            Self::Cancelled => f.write_str("Cancelled."),
            Self::ExportFailed(why) => write!(f, "The saves could not be exported: {why}"),
            Self::Failed(why) => write!(f, "The saves could not be restored: {why}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<ImportError> for SaveError {
    fn from(error: ImportError) -> Self {
        match error {
            ImportError::Cancelled => Self::Cancelled,
            ImportError::NoSpace { needed, free } => Self::NoSpace { needed, free },
            ImportError::TooManyFiles => Self::TooManyFiles {
                found: MAX_ENTRIES + 1,
                limit: MAX_ENTRIES,
            },
            ImportError::Failed(why) => Self::Failed(why),
            other => Self::Failed(other.to_string()),
        }
    }
}

fn failed(error: impl fmt::Display) -> SaveError {
    SaveError::Failed(error.to_string())
}

// ----- the marker -----

/// What the marker file says: `key=value` lines of plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveMarker {
    /// The layout version of the marker.
    pub format: u32,
    /// The game's folder name in the app that exported.
    pub slug: String,
    /// The game's title in the app that exported.
    pub title: String,
    /// `YYYY-MM-DD`, local to the exporting device.
    pub date: String,
    /// The version of the app that exported.
    pub engine: String,
}

impl SaveMarker {
    /// The marker as the text of the file, `format` first.
    pub fn to_text(&self) -> String {
        let one_line = |text: &str| -> String {
            text.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        };
        format!(
            "format={}\nslug={}\ntitle={}\ndate={}\nengine={}\n",
            self.format,
            one_line(&self.slug),
            one_line(&self.title),
            one_line(&self.date),
            one_line(&self.engine)
        )
    }

    /// The marker in `text`; a line that makes no sense is skipped, and a missing key is empty
    /// (the format, 1).
    pub fn parse(text: &str) -> Self {
        let mut marker = Self {
            format: MARKER_FORMAT,
            slug: String::new(),
            title: String::new(),
            date: String::new(),
            engine: String::new(),
        };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().to_owned();
            match key.trim() {
                "format" => marker.format = value.parse().unwrap_or(MARKER_FORMAT),
                "slug" => marker.slug = value,
                "title" => marker.title = value,
                "date" => marker.date = value,
                "engine" => marker.engine = value,
                _ => {}
            }
        }
        marker
    }
}

// ----- the summary -----

/// What a game's save folder holds, for the Saves screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SaveSummary {
    /// How many saves ([`folder_summary`]).
    pub files: usize,
    /// The modification time of the newest, in Unix seconds.
    pub newest: Option<i64>,
}

impl SaveSummary {
    /// The summary line: "3 saves, newest 2026-10-31 18:20", or "No saves yet". `utc_offset` is
    /// the device's local time zone, in seconds east of UTC.
    pub fn text(&self, utc_offset: i32) -> String {
        if self.files == 0 {
            return "No saves yet".to_owned();
        }
        let count = plural(self.files, "save", "saves");
        match self.newest {
            Some(unix) => format!(
                "{count}, newest {}",
                Civil::from_unix(unix, utc_offset).date_and_minute()
            ),
            None => count,
        }
    }
}

/// The saves below `dir` and when the newest was made; a folder that is missing has none, and
/// none is made. A save is a `.sav` file, except `System.sav`, which the game writes without
/// the player saving.
pub fn folder_summary(dir: &Path) -> SaveSummary {
    let mut summary = SaveSummary::default();
    for file in walk(dir).unwrap_or_default() {
        let name = file.relative.rsplit('/').next().unwrap_or_default();
        if is_save_file(name) && !name.eq_ignore_ascii_case(SYSTEM_FILE) {
            summary.files += 1;
            summary.newest = summary.newest.max(Some(file.modified));
        }
    }
    summary
}

// ----- walking folders -----

/// A file below a folder.
pub(crate) struct Found {
    /// `/` separated, relative to the folder.
    pub(crate) relative: String,
    path: PathBuf,
    size: u64,
    pub(crate) modified: i64,
}

fn modified_seconds(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |age| i64::try_from(age.as_secs()).unwrap_or(0))
}

/// Every file below `root`, sorted by relative name; a folder that is missing has none. Links are
/// not followed.
pub(crate) fn walk(root: &Path) -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    let mut folders = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound && folder == root => {
                return Ok(Vec::new());
            }
            Err(error) => return Err(error),
        };
        for entry in entries {
            let entry = entry?;
            let relative = format!("{prefix}{}", entry.file_name().to_string_lossy());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                folders.push((entry.path(), format!("{relative}/")));
            } else if kind.is_file() && !is_temporary_name(&entry.file_name().to_string_lossy()) {
                let meta = entry.metadata()?;
                found.push(Found {
                    relative,
                    path: entry.path(),
                    size: meta.len(),
                    modified: modified_seconds(&meta),
                });
            }
        }
    }
    found.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(found)
}

pub(crate) fn is_save_file(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case(SAVE_EXTENSION))
}

/// `from` copied to `to` with its modification time, so that the saves keep the dates the game's
/// own list of them shows.
fn copy_keeping_time(from: &Path, to: &Path) -> io::Result<()> {
    step("copy", to);
    fs::copy(from, to)?;
    if let Ok(modified) = fs::metadata(from).and_then(|meta| meta.modified()) {
        fs::File::options()
            .write(true)
            .open(to)?
            .set_modified(modified)?;
    }
    Ok(())
}

/// The folder `from` copied to `to`, files with their times.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for found in walk(from)? {
        let target = to.join(&found.relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        copy_keeping_time(&found.path, &target)?;
    }
    Ok(())
}

/// The entry of `folder` called `name` ignoring case, the exact spelling first.
fn child_ignoring_case(folder: &Path, name: &str) -> Option<PathBuf> {
    let exact = folder.join(name);
    if exact.symlink_metadata().is_ok() {
        return Some(exact);
    }
    let wanted = name.to_lowercase();
    let mut names: Vec<String> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|candidate| candidate.to_lowercase() == wanted)
        .collect();
    names.sort();
    names.first().map(|found| folder.join(found))
}

/// Moves the staged file `from` to `relative` inside `merged`. A folder of the path takes the
/// spelling of one already there; a file of the same name but for its case is replaced (the pick's
/// spelling stays), as a Windows disk would.
fn place(merged: &Path, relative: &str, from: &Path) -> io::Result<()> {
    let parts: Vec<&str> = relative.split('/').collect();
    let (name, folders) = parts
        .split_last()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let mut folder = merged.to_path_buf();
    for part in folders {
        folder = child_ignoring_case(&folder, part).unwrap_or_else(|| folder.join(part));
    }
    fs::create_dir_all(&folder)?;
    step("place", &folder.join(name));
    if let Some(existing) = child_ignoring_case(&folder, name) {
        fs::remove_file(existing)?;
    }
    fs::rename(from, folder.join(name))
}

/// Marks an operation of an import a power cut can come before; the tests cut here.
#[cfg(not(test))]
fn step(_operation: &str, _path: &Path) {}

#[cfg(test)]
use tests::step;

/// `from` renamed to `to`.
fn move_to(from: &Path, to: &Path) -> io::Result<()> {
    step("rename", to);
    fs::rename(from, to)
}

/// The names in `folder` written to disk: what was made in it or renamed to or from it stays so
/// after a power cut. Only Unix can ask for this; a file system that refuses is left to itself.
fn sync_folder(folder: &Path) -> io::Result<()> {
    step("sync", folder);
    #[cfg(unix)]
    if let Err(error) = fs::File::open(folder).and_then(|folder| folder.sync_all()) {
        if !matches!(
            error.kind(),
            io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
        ) {
            return Err(error);
        }
        log::debug!("a folder was not synced: {error}");
    }
    Ok(())
}

/// [`sync_folder`] of the folder `path` is in.
fn sync_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => sync_folder(parent),
        _ => Ok(()),
    }
}

/// Every file and folder of `folder`, itself included, written to disk.
fn sync_tree(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            sync_tree(&entry.path())?;
        } else if kind.is_file() {
            step("sync", &entry.path());
            // Windows only flushes a file opened for writing.
            fs::File::options()
                .read(true)
                .write(cfg!(windows))
                .open(entry.path())?
                .sync_all()?;
        }
    }
    sync_folder(folder)
}

/// Puts back what an import cut short between its renames had moved aside: the saves when no
/// folder took their place (`merged` is still there), and the backup of the import before.
fn recover(merged: &Path, replaced: &Path, save_dir: &Path, backup_dir: &Path) -> io::Result<()> {
    if merged.is_dir() && !save_dir.exists() && backup_dir.is_dir() {
        move_to(backup_dir, save_dir)?;
        sync_parent(save_dir)?;
        sync_parent(backup_dir)?;
    }
    if !backup_dir.exists() && replaced.is_dir() {
        move_to(replaced, backup_dir)?;
        sync_parent(backup_dir)?;
    }
    Ok(())
}

fn remove_tree(path: &Path) {
    let _ = fs::remove_dir_all(path);
}

// ----- what an import takes -----

/// What of a pick is restored.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SavePlan {
    /// The pick holds the marker: every file is restored.
    pub marked: bool,
    /// The marker's index in the listing, when there is one.
    pub marker: Option<usize>,
    /// The files to copy: the index into the listing and the destination, relative to the save
    /// folder.
    pub copies: Vec<(usize, String)>,
    /// How many files of the pick are left out (a Windows game's `Data` folder, its executable).
    pub ignored: usize,
    /// How many files are left out because another one has the same name but for its case.
    pub ignored_duplicates: usize,
    /// The listed size of the files to copy.
    pub bytes: u64,
}

/// A file of the pick below a `Save` folder: its place in the listing, and the rest of its path
/// below that folder.
struct InSaveFolder {
    index: usize,
    depth: usize,
    /// The path up to and including the folder, lowercased.
    folder: String,
    rest: String,
}

/// The shallowest group of `candidates` (by depth), as a list; `ManySaveFolders` when more than
/// one folder is as shallow.
fn shallowest(candidates: Vec<InSaveFolder>) -> Result<Vec<InSaveFolder>, SaveError> {
    let Some(depth) = candidates.iter().map(|c| c.depth).min() else {
        return Ok(Vec::new());
    };
    let at_depth: Vec<InSaveFolder> = candidates
        .into_iter()
        .filter(|candidate| candidate.depth == depth)
        .collect();
    let first = at_depth[0].folder.clone();
    if at_depth.iter().any(|candidate| candidate.folder != first) {
        return Err(SaveError::ManySaveFolders);
    }
    Ok(at_depth)
}

/// What of the listing `entries` of a picked folder or archive is restored ([`SavePlan`]).
///
/// With [`MARKER_FILE`] at the root of the pick: every other file, named as in the pick. Without
/// it: the files below the shallowest folder named `Save` (ignoring case, at most
/// [`MAX_SAVE_DEPTH`] deep), in `Save/`; and when there is none, the `.sav` files of the
/// shallowest folder that holds some, in `Save/`. Everything else is counted as ignored. Names
/// that differ only by case are one file: the first in sorted order is kept.
///
/// # Errors
///
/// A name points outside the save folder, there are too many files or bytes, several folders
/// compete, or nothing is left ([`SaveError`]).
pub fn save_plan(entries: &[SourceEntry]) -> Result<SavePlan, SaveError> {
    if entries.len() > MAX_ENTRIES {
        return Err(SaveError::TooManyFiles {
            found: entries.len(),
            limit: MAX_ENTRIES,
        });
    }
    if let Some(entry) = entries.iter().find(|entry| escapes(&entry.path)) {
        return Err(SaveError::UnsafeName(entry.path.clone()));
    }
    let normalized: Vec<(usize, String)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| Some((index, normalize_path(&entry.path)?)))
        .collect();
    let marker = normalized
        .iter()
        .find(|(_, path)| path.eq_ignore_ascii_case(MARKER_FILE))
        .map(|(index, _)| *index);

    let chosen: Vec<(usize, String)> = if marker.is_some() {
        normalized
            .iter()
            .filter(|(index, _)| Some(*index) != marker)
            .cloned()
            .collect()
    } else {
        windows_files(&normalized)?
    };
    let mut plan = SavePlan {
        marked: marker.is_some(),
        marker,
        ignored: normalized.len() - chosen.len() - usize::from(marker.is_some()),
        ..SavePlan::default()
    };

    let mut chosen = chosen;
    chosen.sort_by(|a, b| (a.1.to_lowercase(), &a.1).cmp(&(b.1.to_lowercase(), &b.1)));
    let mut last: Option<String> = None;
    for (index, destination) in chosen {
        let key = destination.to_lowercase();
        if last.as_deref() == Some(key.as_str()) {
            plan.ignored_duplicates += 1;
            continue;
        }
        plan.bytes = plan.bytes.saturating_add(entries[index].size);
        plan.copies.push((index, destination));
        last = Some(key);
    }

    if plan.copies.is_empty() {
        return Err(SaveError::NoSaves);
    }
    if plan.copies.len() > MAX_RESTORE_FILES {
        return Err(SaveError::TooManyFiles {
            found: plan.copies.len(),
            limit: MAX_RESTORE_FILES,
        });
    }
    if plan.bytes > MAX_RESTORE_BYTES {
        return Err(SaveError::TooLarge);
    }
    Ok(plan)
}

/// The files of a Windows game's folder or archive that are saves, named for the save folder:
/// everything below the shallowest `Save` folder, else the `.sav` files of the shallowest folder
/// that has some.
fn windows_files(normalized: &[(usize, String)]) -> Result<Vec<(usize, String)>, SaveError> {
    let mut in_save = Vec::new();
    for (index, path) in normalized {
        let parts: Vec<&str> = path.split('/').collect();
        let folders = &parts[..parts.len() - 1];
        if let Some(at) = folders
            .iter()
            .take(MAX_SAVE_DEPTH)
            .position(|part| part.eq_ignore_ascii_case(SAVE_FOLDER))
        {
            in_save.push(InSaveFolder {
                index: *index,
                depth: at + 1,
                folder: parts[..=at].join("/").to_lowercase(),
                rest: parts[at + 1..].join("/"),
            });
        }
    }
    let in_save = shallowest(in_save)?;
    if !in_save.is_empty() {
        return Ok(in_save
            .into_iter()
            .map(|file| (file.index, format!("{SAVE_FOLDER}/{}", file.rest)))
            .collect());
    }

    // No Save folder: a pile of `.sav` files, in the shallowest folder that has any.
    let mut piled = Vec::new();
    for (index, path) in normalized {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let depth = if folder.is_empty() {
            0
        } else {
            folder.split('/').count()
        };
        if is_save_file(name) && depth <= MAX_SAVE_DEPTH {
            piled.push(InSaveFolder {
                index: *index,
                depth,
                folder: folder.to_lowercase(),
                rest: name.to_owned(),
            });
        }
    }
    Ok(shallowest(piled)?
        .into_iter()
        .map(|file| (file.index, format!("{SAVE_FOLDER}/{}", file.rest)))
        .collect())
}

/// Renames the plan's files to be relative to the `Save` folder, and leaves out what is not
/// below it.
fn below_save_folder(plan: &mut SavePlan, entries: &[SourceEntry]) -> Result<(), SaveError> {
    let before = plan.copies.len();
    plan.copies = std::mem::take(&mut plan.copies)
        .into_iter()
        .filter_map(|(index, path)| {
            let (folder, rest) = path.split_once('/')?;
            folder
                .eq_ignore_ascii_case(SAVE_FOLDER)
                .then(|| (index, rest.to_owned()))
        })
        .collect();
    plan.ignored += before - plan.copies.len();
    plan.bytes = plan
        .copies
        .iter()
        .map(|(index, _)| entries[*index].size)
        .sum();
    if plan.copies.is_empty() {
        return Err(SaveError::NoSaves);
    }
    Ok(())
}

/// A source whose files may not yield more than `cap` bytes in all, whatever the listing said.
struct CappedSource<'a> {
    inner: &'a dyn GameSource,
    used: Arc<AtomicU64>,
    cap: u64,
}

struct CappedReader {
    inner: Box<dyn Read>,
    used: Arc<AtomicU64>,
    cap: u64,
}

impl Read for CappedReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        let total = self.used.fetch_add(read as u64, Ordering::Relaxed) + read as u64;
        if total > self.cap {
            return Err(io::Error::other(format!(
                "the files hold more than {}",
                mebibytes(self.cap)
            )));
        }
        Ok(read)
    }
}

impl GameSource for CappedSource<'_> {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        self.inner.list()
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
        Ok(Box::new(CappedReader {
            inner: self.inner.open(index)?,
            used: self.used.clone(),
            cap: self.cap,
        }))
    }
}

/// The listing of `source` and what of it is restored. The marker, if there is one, is read:
/// one a newer version wrote is refused.
///
/// # Errors
///
/// The source cannot be listed, or see [`save_plan`] and [`SaveError::NewerFormat`].
pub fn plan_import(source: &dyn GameSource) -> Result<(Vec<SourceEntry>, SavePlan), SaveError> {
    let entries = source.list().map_err(SaveError::Failed)?;
    let plan = save_plan(&entries)?;
    if let Some(index) = plan.marker {
        let mut text = String::new();
        // A marker that cannot be read is still the marker: the pick was made by this app.
        if let Ok(reader) = source.open(index)
            && reader
                .take(MARKER_READ_LIMIT)
                .read_to_string(&mut text)
                .is_ok()
        {
            let marker = SaveMarker::parse(&text);
            if marker.format > MARKER_FORMAT {
                return Err(SaveError::NewerFormat(marker.format));
            }
        }
    }
    Ok((entries, plan))
}

// ----- the store -----

/// What an export is of.
#[derive(Debug, Clone, Copy)]
pub struct ExportInfo<'a> {
    /// The game's folder name.
    pub slug: &'a str,
    /// The game's title.
    pub title: &'a str,
    /// `YYYY-MM-DD`, for the marker.
    pub date: &'a str,
    /// The version of the app.
    pub engine: &'a str,
    /// The time stamped on the marker's entry, Unix seconds.
    pub now: i64,
}

/// What an export wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportedSaves {
    /// How many save-folder files are in the archive (the marker not counted).
    pub files: usize,
    /// The total size of those files, in bytes.
    pub bytes: u64,
}

/// What an import restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportedSaves {
    /// How many files were restored.
    pub files: usize,
    /// Files of the pick that were left out.
    pub ignored: usize,
    /// The pick was an export of this app.
    pub marked: bool,
}

impl ImportedSaves {
    /// What the player is told.
    pub fn summary(&self) -> String {
        format!(
            "{} restored, your previous saves are kept (Undo last import).",
            plural(self.files, "file", "files")
        )
    }
}

/// The saves of every game, and the backup of each game's last import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveStore {
    saves_root: PathBuf,
    backup_root: PathBuf,
    /// The one game's save folder and backup folder, for a store of a game that keeps its
    /// saves somewhere of its own ([`SaveStore::for_folder`]).
    folders: Option<(PathBuf, PathBuf)>,
    /// Whether that save folder is the game's `Save` folder itself, rather than the folder
    /// holding it.
    bare: bool,
    /// The most bytes an import may read, whatever its listing said.
    byte_cap: u64,
}

impl SaveStore {
    /// The store whose games' saves are in `saves_root/<slug>` and whose backups go to
    /// `backup_root/<slug>`. Neither folder need exist yet; they are not inside each other.
    pub fn new(saves_root: impl Into<PathBuf>, backup_root: impl Into<PathBuf>) -> Self {
        Self {
            saves_root: saves_root.into(),
            backup_root: backup_root.into(),
            folders: None,
            bare: false,
            byte_cap: MAX_RESTORE_BYTES,
        }
    }

    /// The store of one game whose saves are in `save_dir`, wherever that is, and whose replaced
    /// saves go to `backup_dir`: the two are on one volume, and neither is inside the other. The
    /// slug its methods are given is only the name in messages and markers.
    pub fn for_folder(save_dir: impl Into<PathBuf>, backup_dir: impl Into<PathBuf>) -> Self {
        let (save_dir, backup_dir) = (save_dir.into(), backup_dir.into());
        let parent = |dir: &Path| dir.parent().map(Path::to_path_buf).unwrap_or_default();
        Self {
            folders: Some((save_dir.clone(), backup_dir.clone())),
            ..Self::new(parent(&save_dir), parent(&backup_dir))
        }
    }

    /// [`SaveStore::for_folder`] for a game's `Save` folder itself, as a game used where it is
    /// has it. Only that folder is copied and renamed, never the game's folder around it; the
    /// archives hold the files below `Save/`, as every other export does.
    pub fn for_save_folder(save_dir: impl Into<PathBuf>, backup_dir: impl Into<PathBuf>) -> Self {
        Self {
            bare: true,
            ..Self::for_folder(save_dir, backup_dir)
        }
    }

    /// The same store with a lower limit on the bytes an import reads.
    #[cfg(test)]
    fn with_byte_cap(mut self, cap: u64) -> Self {
        self.byte_cap = cap;
        self
    }

    /// Returns the folder the games' save folders live below.
    pub fn saves_root(&self) -> &Path {
        &self.saves_root
    }

    /// Returns the folder the replaced saves are kept in.
    pub fn backup_root(&self) -> &Path {
        &self.backup_root
    }

    /// The save folder of game `slug`; `None` when `slug` is no plain folder name.
    pub fn save_dir(&self, slug: &str) -> Option<PathBuf> {
        match &self.folders {
            Some((save_dir, _)) => Some(save_dir.clone()),
            None => is_plain_file_name(slug).then(|| self.saves_root.join(slug)),
        }
    }

    /// The backup folder of game `slug`.
    pub fn backup_dir(&self, slug: &str) -> Option<PathBuf> {
        match &self.folders {
            Some((_, backup_dir)) => Some(backup_dir.clone()),
            None => is_plain_file_name(slug).then(|| self.backup_root.join(slug)),
        }
    }

    /// The earlier copies of the saves of game `slug`, as the running game keeps them.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn history(&self, slug: &str) -> Option<SaveHistory> {
        let save_dir = self.save_dir(slug)?;
        Some(if self.bare {
            SaveHistory::of_game_folder(save_dir.parent()?)
        } else {
            SaveHistory::of_saves_folder(save_dir)
        })
    }

    /// The `.sav` files game `slug` has now, `System.sav` among them, each under the name the
    /// game gives it.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn current_saves(&self, slug: &str) -> Vec<CurrentSave> {
        let Some(dir) = self.save_dir(slug) else {
            return Vec::new();
        };
        let prefix = if self.bare { "Save/" } else { "" };
        walk(&dir)
            .unwrap_or_default()
            .into_iter()
            .filter(|found| is_save_file(&found.relative))
            .map(|found| CurrentSave {
                file: format!("{prefix}{}", found.relative),
                saved_millis: u64::try_from(found.modified).unwrap_or(0) * 1000,
            })
            .collect()
    }

    /// How many saves game `slug` has and when the newest was made ([`folder_summary`]).
    pub fn summary(&self, slug: &str) -> SaveSummary {
        self.save_dir(slug)
            .map_or_else(SaveSummary::default, |dir| folder_summary(&dir))
    }

    /// Whether game `slug` has a `.sav` file to export, `System.sav` included.
    pub fn has_save_files(&self, slug: &str) -> bool {
        self.save_dir(slug).is_some_and(|dir| {
            walk(&dir)
                .unwrap_or_default()
                .iter()
                .any(|file| is_save_file(&file.relative))
        })
    }

    /// Whether an import of game `slug` can be undone.
    pub fn has_backup(&self, slug: &str) -> bool {
        self.backup_dir(slug).is_some_and(|dir| dir.is_dir())
    }

    /// Writes game `slug`'s save folder to `out` as a `.zip`, with the marker first. The caller
    /// flushes and closes `out`.
    ///
    /// # Errors
    ///
    /// The game has no saves, `out` or a save file fails (the archive is incomplete then), or the
    /// export is cancelled (`cancel`).
    pub fn export(
        &self,
        info: &ExportInfo,
        out: &mut dyn Write,
        cancel: &AtomicBool,
        progress: &(dyn Fn(Progress) + Sync),
    ) -> Result<ExportedSaves, SaveError> {
        let export_failed = |error: &dyn fmt::Display| SaveError::ExportFailed(error.to_string());
        let dir = self
            .save_dir(info.slug)
            .ok_or_else(|| export_failed(&format_args!("\"{}\" is no game name", info.slug)))?;
        let files: Vec<Found> = walk(&dir)
            .map_err(|error| export_failed(&error))?
            .into_iter()
            .filter(|file| !file.relative.eq_ignore_ascii_case(MARKER_FILE))
            .collect();
        if files.is_empty() {
            return Err(SaveError::NothingToExport);
        }
        let total = Progress {
            files_total: files.len(),
            bytes_total: files.iter().map(|file| file.size).sum(),
            ..Progress::default()
        };
        progress(total);

        let marker = SaveMarker {
            format: MARKER_FORMAT,
            slug: info.slug.to_owned(),
            title: info.title.to_owned(),
            date: info.date.to_owned(),
            engine: info.engine.to_owned(),
        };
        let mut zip = ZipWriter::new(out);
        zip.add_file(
            MARKER_FILE,
            info.now,
            &mut io::Cursor::new(marker.to_text().into_bytes()),
        )
        .map_err(|error| export_failed(&error))?;
        let (mut files_done, mut bytes_done) = (0, 0u64);
        for file in &files {
            if cancel.load(Ordering::Relaxed) {
                return Err(SaveError::Cancelled);
            }
            let mut input = fs::File::open(&file.path)
                .map_err(|error| export_failed(&format_args!("{}: {error}", file.relative)))?;
            let name = if self.bare {
                format!("{SAVE_FOLDER}/{}", file.relative)
            } else {
                file.relative.clone()
            };
            zip.add_file(&name, file.modified, &mut input)
                .map_err(|error| export_failed(&format_args!("{}: {error}", file.relative)))?;
            files_done += 1;
            bytes_done += file.size;
            progress(Progress {
                files_done,
                bytes_done,
                ..total
            });
        }
        zip.finish().map_err(|error| export_failed(&error))?;
        Ok(ExportedSaves {
            files: files.len(),
            bytes: total.bytes_total,
        })
    }

    /// Restores the saves of `source` into game `slug`'s save folder, after copying the folder as
    /// it is to the backup (which replaces the one before). Files of the folder that are not in
    /// the pick stay; a file in both takes the pick's bytes.
    ///
    /// The files are staged first and merged into a copy of the folder; only then are the folders
    /// swapped with renames, so that on any error, or a cancel, the save folder, and the backup of
    /// an earlier import, are as they were and no hidden folder is left.
    ///
    /// Everything that becomes the save folder or the backup is on disk before the swap. After a
    /// power cut the saves as they were are in the save folder or in the backup, or the restored
    /// ones are complete in the save folder; the next import first puts back what was moved
    /// aside.
    ///
    /// # Errors
    ///
    /// See [`SaveError`].
    pub fn import(
        &self,
        source: &dyn GameSource,
        slug: &str,
        options: &ImportOptions,
        progress: &(dyn Fn(Progress) + Sync),
    ) -> Result<ImportedSaves, SaveError> {
        let (save_dir, backup_dir) = self
            .save_dir(slug)
            .zip(self.backup_dir(slug))
            .ok_or_else(|| failed(format!("\"{slug}\" is no game name")))?;
        let (entries, mut plan) = plan_import(source)?;
        if self.bare {
            below_save_folder(&mut plan, &entries)?;
        }
        let capped = CappedSource {
            inner: source,
            used: Arc::new(AtomicU64::new(0)),
            cap: self.byte_cap,
        };

        fs::create_dir_all(&self.saves_root).map_err(failed)?;
        let staging = self.saves_root.join(format!(".importing-{slug}"));
        let merged = self.saves_root.join(format!(".merged-{slug}"));
        let replaced = self.backup_root.join(format!(".replaced-{slug}"));
        recover(&merged, &replaced, &save_dir, &backup_dir).map_err(failed)?;
        let present: u64 = walk(&save_dir)
            .map_err(failed)?
            .iter()
            .map(|file| file.size)
            .sum();
        let needed = plan.bytes.saturating_add(present);
        if let Some(free) = (options.free_bytes)(&self.saves_root)
            && free < needed
        {
            return Err(SaveError::NoSpace { needed, free });
        }

        // What a crash left behind.
        for stale in [&staging, &merged, &replaced] {
            remove_tree(stale);
        }
        let total = Progress {
            files_total: plan.copies.len(),
            bytes_total: plan.bytes,
            ..Progress::default()
        };
        let outcome = fs::create_dir_all(&staging)
            .map_err(failed)
            .and_then(|()| {
                copy_into(
                    &capped,
                    &staging,
                    &plan.copies,
                    &entries,
                    total,
                    options,
                    progress,
                )
                .map_err(SaveError::from)
            })
            .and_then(|()| {
                self.swap_in(&staging, &merged, &replaced, &save_dir, &backup_dir)
                    .map_err(failed)
            });
        remove_tree(&staging);
        remove_tree(&merged);
        outcome.map(|()| ImportedSaves {
            files: plan.copies.len(),
            ignored: plan.ignored + plan.ignored_duplicates,
            marked: plan.marked,
        })
    }

    /// Merges the `staging` folder into a copy of `save_dir` (`merged`) and swaps: `save_dir`
    /// becomes `backup_dir`, `merged` becomes `save_dir`. Every step that fails is undone.
    fn swap_in(
        &self,
        staging: &Path,
        merged: &Path,
        replaced: &Path,
        save_dir: &Path,
        backup_dir: &Path,
    ) -> io::Result<()> {
        if save_dir.is_dir() {
            copy_tree(save_dir, merged)?;
        } else {
            fs::create_dir_all(merged)?;
        }
        for staged in walk(staging)? {
            place(merged, &staged.relative, &staged.path)?;
        }

        sync_tree(merged)?;
        if save_dir.is_dir() {
            sync_tree(save_dir)?;
        }

        fs::create_dir_all(&self.backup_root)?;
        sync_parent(&self.backup_root)?;
        sync_parent(&self.saves_root)?;
        let had_backup = backup_dir.exists();
        if had_backup {
            move_to(backup_dir, replaced)?;
        }
        let restore_backup = || {
            if had_backup {
                let _ = fs::rename(replaced, backup_dir);
            }
        };
        let had_saves = save_dir.is_dir();
        let moved = if had_saves {
            move_to(save_dir, backup_dir)
        } else {
            // No saves before: the backup is an empty folder, and undoing leaves none.
            fs::create_dir_all(backup_dir)
        };
        if let Err(error) = moved {
            restore_backup();
            return Err(error);
        }
        let restore_saves = || {
            if had_saves {
                let _ = fs::rename(backup_dir, save_dir);
            } else {
                let _ = fs::remove_dir(backup_dir);
            }
            restore_backup();
        };
        // The backup's new name first, so that the saves are never without one on disk.
        if let Err(error) = sync_folder(&self.backup_root)
            .and_then(|()| sync_folder(&self.saves_root))
            .and_then(|()| move_to(merged, save_dir))
        {
            restore_saves();
            return Err(error);
        }
        // The restore is done: a failure here only keeps the older backup for longer.
        match sync_folder(&self.saves_root) {
            Ok(()) => {
                step("remove", replaced);
                remove_tree(replaced);
            }
            Err(error) => log::warn!("the restored saves were not synced: {error}"),
        }
        Ok(())
    }

    /// Brings back the saves of game `slug` as they were before its last import: the files the
    /// import added go, the ones it replaced come back. The backup is gone afterwards. Returns
    /// how many files the folder holds.
    ///
    /// # Errors
    ///
    /// There is no backup ([`SaveError::NoBackup`]; nothing changes), or the folders cannot be
    /// swapped (nothing changes then either).
    pub fn undo(&self, slug: &str) -> Result<usize, SaveError> {
        let (save_dir, backup_dir) = self
            .save_dir(slug)
            .zip(self.backup_dir(slug))
            .ok_or_else(|| failed(format!("\"{slug}\" is no game name")))?;
        if !backup_dir.is_dir() {
            return Err(SaveError::NoBackup);
        }
        fs::create_dir_all(&self.saves_root).map_err(failed)?;
        let undone = self.saves_root.join(format!(".undone-{slug}"));
        remove_tree(&undone);
        let had_saves = save_dir.is_dir();
        if had_saves {
            fs::rename(&save_dir, &undone).map_err(failed)?;
        }
        if let Err(error) = fs::rename(&backup_dir, &save_dir) {
            if had_saves {
                let _ = fs::rename(&undone, &save_dir);
            }
            return Err(failed(error));
        }
        remove_tree(&undone);
        Ok(walk(&save_dir).map_err(failed)?.len())
    }
}

#[cfg(test)]
mod tests;
