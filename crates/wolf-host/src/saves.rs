// crates/wolf-host/src/saves.rs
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
use crate::settings::is_plain_file_name;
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
    TooManyFiles { found: usize, limit: usize },
    /// More bytes to restore than [`MAX_RESTORE_BYTES`].
    TooLarge,
    /// The pick holds several `Save` folders and there is no telling which is the game's.
    ManySaveFolders,
    /// The marker is of a layout a newer version wrote.
    NewerFormat(u32),
    /// The device has too little room.
    NoSpace { needed: u64, free: u64 },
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
    pub format: u32,
    /// The game's folder name in the app that exported.
    pub slug: String,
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
    /// How many `.sav` files.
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

// ----- walking folders -----

/// A file below a folder.
struct Found {
    /// `/` separated, relative to the folder.
    relative: String,
    path: PathBuf,
    size: u64,
    modified: i64,
}

fn modified_seconds(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |age| i64::try_from(age.as_secs()).unwrap_or(0))
}

/// Every file below `root`, sorted by relative name; a folder that is missing has none. Links are
/// not followed.
fn walk(root: &Path) -> io::Result<Vec<Found>> {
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
            } else if kind.is_file() {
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

fn is_save_file(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case(SAVE_EXTENSION))
}

/// `from` copied to `to` with its modification time, so that the saves keep the dates the game's
/// own list of them shows.
fn copy_keeping_time(from: &Path, to: &Path) -> io::Result<()> {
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
    if let Some(existing) = child_ignoring_case(&folder, name) {
        fs::remove_file(existing)?;
    }
    fs::rename(from, folder.join(name))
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
    pub slug: &'a str,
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
    pub bytes: u64,
}

/// What an import restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportedSaves {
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
            byte_cap: MAX_RESTORE_BYTES,
        }
    }

    /// The same store with a lower limit on the bytes an import reads.
    #[cfg(test)]
    fn with_byte_cap(mut self, cap: u64) -> Self {
        self.byte_cap = cap;
        self
    }

    pub fn saves_root(&self) -> &Path {
        &self.saves_root
    }

    pub fn backup_root(&self) -> &Path {
        &self.backup_root
    }

    /// The save folder of game `slug`; `None` when `slug` is no plain folder name.
    pub fn save_dir(&self, slug: &str) -> Option<PathBuf> {
        is_plain_file_name(slug).then(|| self.saves_root.join(slug))
    }

    /// The backup folder of game `slug`.
    pub fn backup_dir(&self, slug: &str) -> Option<PathBuf> {
        is_plain_file_name(slug).then(|| self.backup_root.join(slug))
    }

    /// How many saves game `slug` has and when the newest was made.
    pub fn summary(&self, slug: &str) -> SaveSummary {
        let Some(dir) = self.save_dir(slug) else {
            return SaveSummary::default();
        };
        let found = walk(&dir).unwrap_or_default();
        let mut summary = SaveSummary::default();
        for file in found.iter().filter(|file| is_save_file(&file.relative)) {
            summary.files += 1;
            summary.newest = summary.newest.max(Some(file.modified));
        }
        summary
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
            zip.add_file(&file.relative, file.modified, &mut input)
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
        let (entries, plan) = plan_import(source)?;
        let capped = CappedSource {
            inner: source,
            used: Arc::new(AtomicU64::new(0)),
            cap: self.byte_cap,
        };

        fs::create_dir_all(&self.saves_root).map_err(failed)?;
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

        let staging = self.saves_root.join(format!(".importing-{slug}"));
        let merged = self.saves_root.join(format!(".merged-{slug}"));
        let replaced = self.backup_root.join(format!(".replaced-{slug}"));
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

        fs::create_dir_all(&self.backup_root)?;
        let had_backup = backup_dir.exists();
        if had_backup {
            fs::rename(backup_dir, replaced)?;
        }
        let restore_backup = || {
            if had_backup {
                let _ = fs::rename(replaced, backup_dir);
            }
        };
        let had_saves = save_dir.is_dir();
        let moved = if had_saves {
            fs::rename(save_dir, backup_dir)
        } else {
            // No saves before: the backup is an empty folder, and undoing leaves none.
            fs::create_dir_all(backup_dir)
        };
        if let Err(error) = moved {
            restore_backup();
            return Err(error);
        }
        if let Err(error) = fs::rename(merged, save_dir) {
            if had_saves {
                let _ = fs::rename(backup_dir, save_dir);
            } else {
                let _ = fs::remove_dir(backup_dir);
            }
            restore_backup();
            return Err(error);
        }
        remove_tree(replaced);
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
mod tests {
    use super::*;
    use crate::import::test_support::MemorySource;
    use crate::sideload::test_support::{ZipFile, zip_files};
    use crate::zip_source::ZipSource;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, SystemTime};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-host-saves-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn store(&self) -> SaveStore {
            SaveStore::new(self.0.join("Saves"), self.0.join("SavesBackup"))
        }

        fn write(&self, relative: &str, bytes: &[u8]) {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Every file below `root` with its bytes.
    fn snapshot(root: &Path) -> Vec<(String, Vec<u8>)> {
        walk(root)
            .unwrap()
            .into_iter()
            .map(|file| (file.relative, fs::read(file.path).unwrap()))
            .collect()
    }

    fn files(spec: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
        spec.iter()
            .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
            .collect()
    }

    fn options(cancel: &AtomicBool) -> ImportOptions<'_> {
        ImportOptions {
            workers: 2,
            cancel,
            free_bytes: &|_| Some(u64::MAX),
        }
    }

    fn import(store: &SaveStore, source: &dyn GameSource) -> Result<ImportedSaves, SaveError> {
        let cancel = AtomicBool::new(false);
        store.import(source, "game", &options(&cancel), &|_| {})
    }

    fn export_bytes(store: &SaveStore) -> Vec<u8> {
        let mut out = Vec::new();
        store
            .export(
                &ExportInfo {
                    slug: "game",
                    title: "My Game",
                    date: "2026-10-31",
                    engine: "0.1.0",
                    now: 1_793_470_807,
                },
                &mut out,
                &AtomicBool::new(false),
                &|_| {},
            )
            .unwrap();
        out
    }

    fn zip_source(bytes: Vec<u8>) -> ZipSource<Vec<u8>> {
        let len = bytes.len() as u64;
        ZipSource::new(Arc::new(bytes), len).unwrap()
    }

    /// A staging, merge or undo folder left in the roots.
    fn leftovers(temp: &TempDir) -> Vec<String> {
        let mut left = Vec::new();
        for root in ["Saves", "SavesBackup"] {
            if let Ok(entries) = fs::read_dir(temp.0.join(root)) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        left.push(format!("{root}/{name}"));
                    }
                }
            }
        }
        left
    }

    // ----- export and import -----

    #[test]
    fn exported_saves_import_into_an_empty_folder_byte_for_byte() {
        let from = TempDir::new();
        from.write("Saves/game/Save/SaveData01.sav", b"slot one");
        from.write("Saves/game/Save/AutoSave.sav", &[0u8; 3000]);
        from.write(
            "Saves/game/Save/System.sav",
            &(0..=255).collect::<Vec<u8>>(),
        );
        from.write("Saves/game/Save/セーブ.sav", b"japanese name");
        from.write("Saves/game/memo/メモ.txt", b"written by a command 122");
        let zip = export_bytes(&from.store());

        let to = TempDir::new();
        let imported = import(&to.store(), &zip_source(zip)).unwrap();
        assert_eq!(imported.files, 5);
        assert!(imported.marked);
        assert_eq!(
            snapshot(&to.0.join("Saves/game")),
            snapshot(&from.0.join("Saves/game")),
            "the same files, names and bytes"
        );
        assert!(
            !to.0.join("Saves/game").join(MARKER_FILE).exists(),
            "the marker is not a save"
        );
        assert_eq!(leftovers(&to), Vec::<String>::new());
    }

    #[test]
    fn the_marker_is_the_first_entry_and_says_whose_saves_they_are() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/SaveData01.sav", b"a");
        // A file of that name in the folder is not exported twice.
        temp.write("Saves/game/easywolf-saves.txt", b"not the marker");
        let zip = export_bytes(&temp.store());
        let entries = crate::sideload::read_zip_directory(&zip).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, [MARKER_FILE, "Save/SaveData01.sav"]);
        let text = crate::sideload::read_zip_entry(&zip, &entries[0]).unwrap();
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "format=1\nslug=game\ntitle=My Game\ndate=2026-10-31\nengine=0.1.0\n"
        );
        let marker = SaveMarker::parse(
            "format=1\nslug=game\ntitle=My Game\ndate=2026-10-31\nengine=0.1.0\nfuture=yes\nnonsense\n",
        );
        assert_eq!(marker.slug, "game");
        assert_eq!(marker.date, "2026-10-31");
        assert_eq!(SaveMarker::parse(&marker.to_text()), marker);
    }

    #[test]
    fn a_game_without_saves_exports_nothing() {
        let temp = TempDir::new();
        let mut out = Vec::new();
        let info = ExportInfo {
            slug: "game",
            title: "t",
            date: "d",
            engine: "e",
            now: 0,
        };
        let cancel = AtomicBool::new(false);
        assert_eq!(
            temp.store().export(&info, &mut out, &cancel, &|_| {}),
            Err(SaveError::NothingToExport)
        );
        assert!(out.is_empty());
        // An empty folder is the same.
        fs::create_dir_all(temp.0.join("Saves/game/Save")).unwrap();
        assert_eq!(
            temp.store().export(&info, &mut out, &cancel, &|_| {}),
            Err(SaveError::NothingToExport)
        );
    }

    #[test]
    fn a_failing_writer_or_a_cancel_ends_the_export_with_an_error() {
        struct Full(usize);
        impl Write for Full {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.0 < buf.len() {
                    return Err(io::Error::other("no space left on the device"));
                }
                self.0 -= buf.len();
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let temp = TempDir::new();
        temp.write("Saves/game/Save/SaveData01.sav", &vec![5u8; 50_000]);
        temp.write("Saves/game/Save/SaveData02.sav", &vec![6u8; 50_000]);
        let info = ExportInfo {
            slug: "game",
            title: "t",
            date: "d",
            engine: "e",
            now: 0,
        };
        let error = temp
            .store()
            .export(&info, &mut Full(150), &AtomicBool::new(false), &|_| {})
            .unwrap_err();
        let SaveError::ExportFailed(why) = &error else {
            panic!("{error:?}");
        };
        assert!(why.contains("no space left"), "{why}");
        assert!(
            error
                .to_string()
                .starts_with("The saves could not be exported")
        );

        let cancelled =
            temp.store()
                .export(&info, &mut Vec::new(), &AtomicBool::new(true), &|_| {});
        assert_eq!(cancelled, Err(SaveError::Cancelled));
    }

    #[test]
    fn an_export_reports_its_progress() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/a.sav", b"12345");
        temp.write("Saves/game/Save/b.sav", b"123");
        let seen = std::sync::Mutex::new(Vec::new());
        temp.store()
            .export(
                &ExportInfo {
                    slug: "game",
                    title: "t",
                    date: "d",
                    engine: "e",
                    now: 0,
                },
                &mut Vec::new(),
                &AtomicBool::new(false),
                &|now| seen.lock().unwrap().push(now),
            )
            .unwrap();
        let seen = seen.into_inner().unwrap();
        let last = seen.last().unwrap();
        assert_eq!((last.files_done, last.files_total), (2, 2));
        assert_eq!((last.bytes_done, last.bytes_total), (8, 8));
    }

    // ----- what an import takes -----

    #[test]
    fn a_windows_game_zip_gives_its_save_files_and_nothing_else() {
        let temp = TempDir::new();
        let zip = zip_files(&[
            ZipFile::new(b"Game/Game.exe", b"MZ", true),
            ZipFile::new(b"Game/Data/BasicData/Game.dat", b"dat", true),
            ZipFile::new(b"Game/Data/MapData/a.mps", b"map", true),
            ZipFile::new(b"Game/Save/SaveData01.sav", b"slot 1", true),
            ZipFile::new(b"Game/Save/System.sav", b"system", false),
            ZipFile::new(b"Game/readme.txt", b"read me", true),
        ]);
        let imported = import(&temp.store(), &zip_source(zip)).unwrap();
        assert!(!imported.marked);
        assert_eq!(imported.files, 2);
        assert_eq!(imported.ignored, 4);
        assert_eq!(
            snapshot(&temp.0.join("Saves/game")),
            files(&[
                ("Save/SaveData01.sav", b"slot 1"),
                ("Save/System.sav", b"system")
            ])
        );
    }

    #[test]
    fn a_save_folder_in_any_case_and_up_to_three_deep_is_found() {
        let temp = TempDir::new();
        for (path, found) in [
            ("SAVE/a.sav", true),
            ("Game/save/a.sav", true),
            ("Pack/Game/Save/a.sav", true),
            ("Pack/Game/Save/Nested/b.dat", true),
            ("A/B/C/Save/a.sav", false),
        ] {
            let source = MemorySource::new(&[(path, b"x")]);
            let plan = plan_import(&source).map(|(_, plan)| plan);
            assert_eq!(plan.is_ok(), found, "{path}: {plan:?}");
        }
        // The destination is `Save/` whatever the pick called it, below it as the pick has it.
        let source = MemorySource::new(&[
            ("Pack/Game/sAvE/a.sav", b"1"),
            ("Pack/Game/sAvE/Nested/b.dat", b"2"),
        ]);
        import(&temp.store(), &source).unwrap();
        assert_eq!(
            snapshot(&temp.0.join("Saves/game")),
            files(&[("Save/Nested/b.dat", b"2"), ("Save/a.sav", b"1")])
        );
    }

    #[test]
    fn a_bare_pile_of_sav_files_goes_to_the_save_folder() {
        let temp = TempDir::new();
        let source = MemorySource::new(&[
            ("SaveData01.sav", b"one"),
            ("AutoSave.SAV", b"auto"),
            ("notes.txt", b"not a save"),
        ]);
        let imported = import(&temp.store(), &source).unwrap();
        assert_eq!((imported.files, imported.ignored), (2, 1));
        assert_eq!(
            snapshot(&temp.0.join("Saves/game")),
            files(&[
                ("Save/AutoSave.SAV", b"auto"),
                ("Save/SaveData01.sav", b"one")
            ])
        );
        // A pile inside a wrapper folder is found too.
        let temp = TempDir::new();
        let wrapped = MemorySource::new(&[("Backup/SaveData01.sav", b"one")]);
        import(&temp.store(), &wrapped).unwrap();
        assert!(temp.0.join("Saves/game/Save/SaveData01.sav").is_file());
    }

    #[test]
    fn a_pick_with_the_marker_restores_every_file() {
        let temp = TempDir::new();
        let zip = zip_files(&[
            ZipFile::new(
                b"easywolf-saves.txt",
                b"format=1\nslug=game\ntitle=Game\ndate=2026-10-31\nengine=0.1.0\n",
                false,
            ),
            ZipFile::new(b"Save/SaveData01.sav", b"one", true),
            ZipFile::new(b"memo/notes.txt", b"from command 122", true),
            ZipFile::new(
                b"Data/not-a-windows-game.dat",
                b"kept: marked picks are whole",
                true,
            ),
        ]);
        let imported = import(&temp.store(), &zip_source(zip)).unwrap();
        assert!(imported.marked);
        assert_eq!(imported.files, 3);
        assert_eq!(
            snapshot(&temp.0.join("Saves/game")),
            files(&[
                (
                    "Data/not-a-windows-game.dat",
                    b"kept: marked picks are whole"
                ),
                ("Save/SaveData01.sav", b"one"),
                ("memo/notes.txt", b"from command 122"),
            ])
        );
    }

    #[test]
    fn an_exported_folder_picked_as_a_folder_restores_too() {
        // A folder pick lists the files with the marker among them, as a zip does.
        let temp = TempDir::new();
        let source = MemorySource::new(&[
            ("easywolf-saves.txt", b"format=1\n"),
            ("Save/SaveData01.sav", b"one"),
            ("System.sav", b"system at the root"),
        ]);
        let imported = import(&temp.store(), &source).unwrap();
        assert_eq!(imported.files, 2);
        assert!(temp.0.join("Saves/game/System.sav").is_file());
    }

    #[test]
    fn two_save_folders_as_deep_are_refused_but_a_shallower_one_wins() {
        let source = MemorySource::new(&[("One/Save/a.sav", b"1"), ("Two/Save/a.sav", b"2")]);
        assert_eq!(plan_import(&source).err(), Some(SaveError::ManySaveFolders));
        let source = MemorySource::new(&[("Save/a.sav", b"1"), ("Two/Save/a.sav", b"2")]);
        let (_, plan) = plan_import(&source).unwrap();
        assert_eq!(plan.copies.len(), 1);
        assert_eq!(plan.copies[0].1, "Save/a.sav");
        // Two piles of `.sav` files are as ambiguous.
        let source = MemorySource::new(&[("One/a.sav", b"1"), ("Two/b.sav", b"2")]);
        assert_eq!(plan_import(&source).err(), Some(SaveError::ManySaveFolders));
    }

    #[test]
    fn names_that_differ_only_by_case_are_one_file() {
        let source = MemorySource::new(&[
            ("Save/SaveData01.sav", b"first"),
            ("save/SAVEDATA01.SAV", b"second"),
        ]);
        let (_, plan) = plan_import(&source).unwrap();
        // The folders differ by case too: shallowest ties on one folder (lowercased).
        assert_eq!(plan.copies.len(), 1);
        assert_eq!(plan.ignored_duplicates, 1);
    }

    #[test]
    fn a_marker_of_a_newer_format_is_refused() {
        let source =
            MemorySource::new(&[("easywolf-saves.txt", b"format=2\n"), ("Save/a.sav", b"1")]);
        let error = plan_import(&source).err().unwrap();
        assert_eq!(error, SaveError::NewerFormat(2));
        assert!(error.to_string().contains("newer version"));
        // A marker with no readable format is the first format.
        let source = MemorySource::new(&[("easywolf-saves.txt", b"???"), ("Save/a.sav", b"1")]);
        assert!(plan_import(&source).is_ok());
    }

    // ----- refusals leave nothing behind -----

    /// A source that lists `sizes` and holds `data` for each entry.
    struct Listed {
        entries: Vec<(String, u64)>,
        data: Vec<u8>,
    }

    impl GameSource for Listed {
        fn list(&self) -> Result<Vec<SourceEntry>, String> {
            Ok(self
                .entries
                .iter()
                .map(|(path, size)| SourceEntry {
                    path: path.clone(),
                    size: *size,
                })
                .collect())
        }

        fn open(&self, _: usize) -> io::Result<Box<dyn Read>> {
            Ok(Box::new(io::Cursor::new(self.data.clone())))
        }
    }

    fn saves_with_content(temp: &TempDir) -> Vec<(String, Vec<u8>)> {
        temp.write("Saves/game/Save/SaveData01.sav", b"mine");
        temp.write("Saves/game/Save/AutoSave.sav", b"auto");
        snapshot(&temp.0.join("Saves/game"))
    }

    #[test]
    fn unsafe_names_are_refused_and_nothing_changes() {
        for bad in [
            "../x.sav",
            "/etc/x.sav",
            "C:\\x.sav",
            "Save/../../x.sav",
            "D:/Save/a.sav",
        ] {
            let temp = TempDir::new();
            let before = saves_with_content(&temp);
            let source = MemorySource::new(&[("Save/ok.sav", b"fine"), (bad, b"evil")]);
            let error = import(&temp.store(), &source).unwrap_err();
            assert!(
                matches!(error, SaveError::UnsafeName(_)),
                "{bad}: {error:?}"
            );
            assert!(error.to_string().contains("Nothing was changed"));
            assert_eq!(snapshot(&temp.0.join("Saves/game")), before, "{bad}");
            assert_eq!(leftovers(&temp), Vec::<String>::new(), "{bad}");
            assert!(!temp.store().has_backup("game"), "{bad}");
        }
        // The same in a zip, spelled with backslashes.
        let temp = TempDir::new();
        let before = saves_with_content(&temp);
        let zip = zip_files(&[
            ZipFile::new(b"Save/ok.sav", b"fine", true),
            ZipFile::new(b"..\\..\\evil.sav", b"evil", true),
        ]);
        assert!(matches!(
            import(&temp.store(), &zip_source(zip)),
            Err(SaveError::UnsafeName(_))
        ));
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
    }

    #[test]
    fn too_many_files_or_too_many_bytes_are_refused_and_nothing_changes() {
        let temp = TempDir::new();
        let before = saves_with_content(&temp);
        let many = Listed {
            entries: (0..=MAX_RESTORE_FILES)
                .map(|n| (format!("Save/s{n}.sav"), 1))
                .collect(),
            data: b"x".to_vec(),
        };
        let error = import(&temp.store(), &many).unwrap_err();
        assert_eq!(
            error,
            SaveError::TooManyFiles {
                found: MAX_RESTORE_FILES + 1,
                limit: MAX_RESTORE_FILES
            }
        );
        assert!(error.to_string().contains("2000"));
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
        assert_eq!(leftovers(&temp), Vec::<String>::new());

        let huge = Listed {
            entries: vec![
                ("Save/a.sav".into(), MAX_RESTORE_BYTES / 2 + 1),
                ("Save/b.sav".into(), MAX_RESTORE_BYTES / 2),
            ],
            data: b"x".to_vec(),
        };
        let error = import(&temp.store(), &huge).unwrap_err();
        assert_eq!(error, SaveError::TooLarge);
        assert!(error.to_string().contains("256 MiB"), "{error}");
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
        assert_eq!(leftovers(&temp), Vec::<String>::new());

        // The cap is on what is restored: a game archive of thousands of entries is fine when
        // few of them are saves.
        let mut entries: Vec<(String, u64)> = (0..5000)
            .map(|n| (format!("Game/Data/MapData/m{n}.mps"), 1))
            .collect();
        entries.push(("Game/Save/SaveData01.sav".into(), 1));
        let game = Listed {
            entries,
            data: b"x".to_vec(),
        };
        let imported = import(&temp.store(), &game).unwrap();
        assert_eq!(imported.files, 1);
        assert_eq!(imported.ignored, 5000);
    }

    #[test]
    fn a_listing_that_lies_about_sizes_is_stopped_when_it_reads() {
        // The cap is also on the bytes read, not only on the listed sizes.
        let temp = TempDir::new();
        let before = saves_with_content(&temp);
        struct Endless;
        impl GameSource for Endless {
            fn list(&self) -> Result<Vec<SourceEntry>, String> {
                Ok(vec![SourceEntry {
                    path: "Save/a.sav".into(),
                    size: 0,
                }])
            }
            fn open(&self, _: usize) -> io::Result<Box<dyn Read>> {
                Ok(Box::new(io::repeat(7)))
            }
        }
        let capped = temp.store().with_byte_cap(100_000);
        let cancel = AtomicBool::new(false);
        let error = capped
            .import(&Endless, "game", &options(&cancel), &|_| {})
            .unwrap_err();
        assert!(matches!(error, SaveError::Failed(_)), "{error:?}");
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
        assert_eq!(leftovers(&temp), Vec::<String>::new());
    }

    #[test]
    fn a_pick_with_no_saves_is_refused_and_nothing_changes() {
        let temp = TempDir::new();
        let before = saves_with_content(&temp);
        for source in [
            MemorySource::new(&[("Game/Game.exe", b"MZ"), ("Game/Data/a.mps", b"map")]),
            MemorySource::new(&[("Game/Save/", b"")]),
            MemorySource::new(&[("easywolf-saves.txt", b"format=1\n")]),
            MemorySource::new(&[]),
        ] {
            let error = import(&temp.store(), &source).unwrap_err();
            assert_eq!(error, SaveError::NoSaves);
            assert_eq!(error.to_string(), "There are no saves in it.");
        }
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
        assert_eq!(leftovers(&temp), Vec::<String>::new());
        assert!(!temp.store().has_backup("game"));
    }

    #[test]
    fn a_cancelled_or_failed_import_leaves_the_saves_and_the_backup_alone() {
        let temp = TempDir::new();
        let store = temp.store();
        // A first import makes a backup.
        import(
            &store,
            &MemorySource::new(&[("Save/SaveData01.sav", b"v1")]),
        )
        .unwrap();
        let (saves, backup) = (
            snapshot(&temp.0.join("Saves/game")),
            snapshot(&temp.0.join("SavesBackup/game")),
        );

        let cancel = AtomicBool::new(false);
        let mut source = MemorySource::new(&[("Save/a.sav", b"1"), ("Save/b.sav", b"2")]);
        // The cancel arrives while the files are read.
        let flag = Arc::new(AtomicBool::new(false));
        let raise = flag.clone();
        source.on_open = Some(Box::new(move |_| raise.store(true, Ordering::Relaxed)));
        let error = store
            .import(
                &source,
                "game",
                &ImportOptions {
                    workers: 1,
                    cancel: &flag,
                    free_bytes: &|_| Some(u64::MAX),
                },
                &|_| {},
            )
            .unwrap_err();
        assert_eq!(error, SaveError::Cancelled);

        let mut broken = MemorySource::new(&[("Save/a.sav", b"1"), ("Save/b.sav", b"2")]);
        broken.fail_on = Some("Save/b.sav".into());
        let error = store
            .import(&broken, "game", &options(&cancel), &|_| {})
            .unwrap_err();
        assert!(matches!(error, SaveError::Failed(_)), "{error:?}");
        assert!(error.to_string().contains("b.sav"));

        assert_eq!(snapshot(&temp.0.join("Saves/game")), saves);
        assert_eq!(snapshot(&temp.0.join("SavesBackup/game")), backup);
        assert_eq!(leftovers(&temp), Vec::<String>::new());
    }

    #[test]
    fn an_import_that_does_not_fit_is_refused_before_anything_is_written() {
        let temp = TempDir::new();
        let before = saves_with_content(&temp);
        let source = MemorySource::new(&[("Save/big.sav", &[1u8; 5000])]);
        let cancel = AtomicBool::new(false);
        let error = temp
            .store()
            .import(
                &source,
                "game",
                &ImportOptions {
                    workers: 1,
                    cancel: &cancel,
                    free_bytes: &|_| Some(1000),
                },
                &|_| {},
            )
            .unwrap_err();
        assert!(
            matches!(error, SaveError::NoSpace { free: 1000, .. }),
            "{error:?}"
        );
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
        assert_eq!(leftovers(&temp), Vec::<String>::new());
    }

    // ----- merge, backup, undo -----

    #[test]
    fn a_file_only_in_the_folder_stays_and_a_file_in_both_takes_the_picks_bytes() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/SaveData01.sav", b"old one");
        temp.write("Saves/game/Save/SaveData02.sav", b"only mine");
        temp.write("Saves/game/memo/note.txt", b"mine too");
        let source = MemorySource::new(&[
            ("Save/SaveData01.sav", b"new one"),
            ("Save/SaveData03.sav", b"new three"),
        ]);
        import(&temp.store(), &source).unwrap();
        assert_eq!(
            snapshot(&temp.0.join("Saves/game")),
            files(&[
                ("Save/SaveData01.sav", b"new one"),
                ("Save/SaveData02.sav", b"only mine"),
                ("Save/SaveData03.sav", b"new three"),
                ("memo/note.txt", b"mine too"),
            ])
        );
    }

    #[test]
    fn a_file_with_another_case_is_replaced_not_doubled() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/savedata01.SAV", b"old");
        import(
            &temp.store(),
            &MemorySource::new(&[("Save/SaveData01.sav", b"new")]),
        )
        .unwrap();
        assert_eq!(
            snapshot(&temp.0.join("Saves/game")),
            files(&[("Save/SaveData01.sav", b"new")])
        );
        // A folder takes the spelling that is there.
        let temp = TempDir::new();
        temp.write("Saves/game/save/a.sav", b"a");
        import(&temp.store(), &MemorySource::new(&[("Save/b.sav", b"b")])).unwrap();
        assert_eq!(
            snapshot(&temp.0.join("Saves/game")),
            files(&[("save/a.sav", b"a"), ("save/b.sav", b"b")])
        );
    }

    #[test]
    fn an_import_backs_up_the_folder_and_the_next_one_replaces_the_backup() {
        let temp = TempDir::new();
        let store = temp.store();
        temp.write("Saves/game/Save/SaveData01.sav", b"original");
        temp.write("Saves/game/Save/SaveData02.sav", b"second slot");
        assert!(!store.has_backup("game"));

        import(
            &store,
            &MemorySource::new(&[("Save/SaveData01.sav", b"import 1")]),
        )
        .unwrap();
        assert!(store.has_backup("game"));
        assert_eq!(
            snapshot(&temp.0.join("SavesBackup/game")),
            files(&[
                ("Save/SaveData01.sav", b"original"),
                ("Save/SaveData02.sav", b"second slot")
            ])
        );

        import(
            &store,
            &MemorySource::new(&[("Save/SaveData03.sav", b"import 2")]),
        )
        .unwrap();
        assert_eq!(
            snapshot(&temp.0.join("SavesBackup/game")),
            files(&[
                ("Save/SaveData01.sav", b"import 1"),
                ("Save/SaveData02.sav", b"second slot")
            ]),
            "the backup is the folder before the last import"
        );
        assert_eq!(leftovers(&temp), Vec::<String>::new());
    }

    #[test]
    fn undo_brings_back_replaced_files_removes_added_ones_and_drops_the_backup() {
        let temp = TempDir::new();
        let store = temp.store();
        temp.write("Saves/game/Save/SaveData01.sav", b"original");
        temp.write("Saves/game/Save/SaveData02.sav", b"untouched");
        let before = snapshot(&temp.0.join("Saves/game"));
        import(
            &store,
            &MemorySource::new(&[
                ("Save/SaveData01.sav", b"replaced"),
                ("Save/SaveData09.sav", b"added"),
            ]),
        )
        .unwrap();
        // Saves made after the import go too: the folder is as it was before the import.
        temp.write("Saves/game/Save/SaveData05.sav", b"played later");

        assert_eq!(store.undo("game"), Ok(2));
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
        assert!(!store.has_backup("game"));
        assert!(!temp.0.join("SavesBackup/game").exists());
        assert_eq!(leftovers(&temp), Vec::<String>::new());
    }

    #[test]
    fn undoing_the_first_import_of_a_game_with_no_saves_leaves_none() {
        let temp = TempDir::new();
        let store = temp.store();
        import(&store, &MemorySource::new(&[("Save/a.sav", b"1")])).unwrap();
        assert!(store.has_backup("game"));
        assert_eq!(store.undo("game"), Ok(0));
        assert_eq!(store.summary("game"), SaveSummary::default());
        assert!(!store.has_backup("game"));
    }

    #[test]
    fn undo_with_no_backup_does_nothing() {
        let temp = TempDir::new();
        temp.write("Saves/game/Save/a.sav", b"mine");
        let before = snapshot(&temp.0.join("Saves/game"));
        let error = temp.store().undo("game").unwrap_err();
        assert_eq!(error, SaveError::NoBackup);
        assert_eq!(error.to_string(), "There is no import to undo.");
        assert_eq!(snapshot(&temp.0.join("Saves/game")), before);
        assert_eq!(leftovers(&temp), Vec::<String>::new());
    }

    #[test]
    fn saves_keep_their_dates_through_an_import_and_an_undo() {
        let temp = TempDir::new();
        let store = temp.store();
        temp.write("Saves/game/Save/old.sav", b"old");
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs::File::options()
            .write(true)
            .open(temp.0.join("Saves/game/Save/old.sav"))
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        import(&store, &MemorySource::new(&[("Save/new.sav", b"new")])).unwrap();
        let time = |relative: &str| {
            fs::metadata(temp.0.join("Saves/game").join(relative))
                .unwrap()
                .modified()
                .unwrap()
        };
        assert_eq!(time("Save/old.sav"), long_ago, "kept through the merge");
        store.undo("game").unwrap();
        assert_eq!(time("Save/old.sav"), long_ago, "kept through the undo");
    }

    #[test]
    fn a_slug_that_is_no_folder_name_is_refused() {
        let temp = TempDir::new();
        let store = temp.store();
        assert_eq!(store.save_dir("../x"), None);
        assert_eq!(store.backup_dir("a/b"), None);
        assert!(!store.has_backup(".."));
        assert_eq!(store.summary("../x"), SaveSummary::default());
        let cancel = AtomicBool::new(false);
        assert!(
            store
                .import(
                    &MemorySource::new(&[("Save/a.sav", b"1")]),
                    "../x",
                    &options(&cancel),
                    &|_| {}
                )
                .is_err()
        );
        assert!(store.undo("..").is_err());
    }

    // ----- the summary -----

    #[test]
    fn the_summary_counts_sav_files_and_names_the_newest() {
        let temp = TempDir::new();
        let store = temp.store();
        assert_eq!(store.summary("game").text(0), "No saves yet");
        temp.write("Saves/game/Save/SaveData01.sav", b"1");
        temp.write("Saves/game/Save/SaveData02.SAV", b"2");
        temp.write("Saves/game/memo/note.txt", b"not a save");
        let stamp = |relative: &str, unix: u64| {
            fs::File::options()
                .write(true)
                .open(temp.0.join("Saves/game").join(relative))
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(unix))
                .unwrap();
        };
        stamp("Save/SaveData01.sav", 1_793_470_807 - 86_400);
        stamp("Save/SaveData02.SAV", 1_793_470_807);
        stamp("memo/note.txt", 1_793_470_807 + 999_999);
        let summary = store.summary("game");
        assert_eq!(summary.files, 2);
        assert_eq!(summary.text(0), "2 saves, newest 2026-10-31 18:20");
        assert_eq!(summary.text(9 * 3600), "2 saves, newest 2026-11-01 03:20");
        temp.write("Saves/game/Save/SaveData02.SAV", b"2");
        fs::remove_file(temp.0.join("Saves/game/Save/SaveData01.sav")).unwrap();
        assert!(store.summary("game").text(0).starts_with("1 save, newest "));
        assert_eq!(
            SaveSummary {
                files: 3,
                newest: None
            }
            .text(0),
            "3 saves"
        );
    }

    // ----- the owner's real saves -----

    #[test]
    fn the_owners_windows_saves_import_as_a_windows_folder() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.targets/owner_saves/v200");
        if !dir.is_dir() {
            eprintln!("skipped: {} is missing", dir.display());
            return;
        }
        let picked = walk(&dir).unwrap();
        let spec: Vec<(String, Vec<u8>)> = picked
            .iter()
            .map(|file| {
                (
                    // A folder pick names its files below the folder.
                    format!("v200/{}", file.relative),
                    fs::read(&file.path).unwrap(),
                )
            })
            .collect();
        let borrowed: Vec<(&str, &[u8])> = spec
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        let temp = TempDir::new();
        let imported = import(&temp.store(), &MemorySource::new(&borrowed)).unwrap();
        assert!(!imported.marked);
        let names: Vec<&str> = ["AutoSave.sav", "SaveData01.sav", "System.sav"].to_vec();
        for name in names {
            assert_eq!(
                fs::read(temp.0.join("Saves/game/Save").join(name)).unwrap(),
                fs::read(dir.join(name)).unwrap(),
                "{name} is byte-identical"
            );
        }
        assert_eq!(snapshot(&temp.0.join("Saves/game")).len(), 3);
    }
}
