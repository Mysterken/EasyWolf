//! Earlier copies of a game's saves, kept when the game writes over them.
//!
//! The copies are in a folder beside the one the saves are in, never inside it: the game does not
//! see them, they are not counted as saves, an import or its undo does not move them, and no
//! packager ships them. Per file they are the last [`LAST_KEPT`] and the newest of each of the
//! last [`DAYS_KEPT`] days the file was saved on.

use wolf_text::tr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::UNIX_EPOCH;

use crate::calendar::Civil;
use crate::files::write_save;
use crate::settings::{is_temporary_name, write_atomically};

/// Ends the name of the folder the copies are in.
pub const HISTORY_SUFFIX: &str = ".easywolf-history";

/// How many of the newest copies of a file are kept.
pub const LAST_KEPT: usize = 5;

/// Of how many days with saves the newest copy of each is kept as well.
pub const DAYS_KEPT: usize = 3;

/// The largest file a copy is made of; a save is far smaller.
const MAX_KEPT_BYTES: u64 = 64 * 1024 * 1024;

/// Ends the name of a copy. Not `.sav`: a copy is not a save.
const COPY_SUFFIX: &str = ".bak";

/// The folder of saves a game has inside its own folder.
pub(crate) const SAVE_FOLDER: &str = "Save";

/// What the player calls the save `file` (as the game names it): "Save 1", "Autosave", "System
/// data", else the file's name.
#[must_use]
pub fn save_name(file: &str) -> String {
    if let Some(number) = save_number(file) {
        return tr::messages_save_number(number);
    }
    let shown = file
        .split_once('/')
        .filter(|(folder, _)| folder.eq_ignore_ascii_case(SAVE_FOLDER))
        .map_or(file, |(_, rest)| rest);
    match stem_of(file).as_str() {
        "autosave" => tr::messages_autosave().to_owned(),
        "system" => tr::messages_system_data().to_owned(),
        _ => shown.to_owned(),
    }
}

/// The number of a numbered save: 1 of `Save/SaveData01.sav`.
#[must_use]
pub fn save_number(file: &str) -> Option<u32> {
    stem_of(file).strip_prefix("savedata")?.parse().ok()
}

/// The file's name without its folders and extension, in lower case.
fn stem_of(file: &str) -> String {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_ascii_lowercase()
}

/// A save as the game has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentSave {
    /// The file, as the game names it (`Save/SaveData01.sav`).
    pub file: String,
    /// When it was last written, in milliseconds since 1970.
    pub saved_millis: u64,
}

/// The copies of the saves of one game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveHistory {
    /// The folder the game's file names start at.
    root: PathBuf,
    /// Where the copies are.
    dir: PathBuf,
    /// The offset from UTC that says where a day begins, in seconds east.
    utc_offset: i32,
}

/// One earlier copy of a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptSave {
    /// The file it is a copy of, as the game names it (`Save/SaveData01.sav`).
    pub file: String,
    /// When that content was saved, in milliseconds since 1970.
    pub saved_millis: u64,
    /// How large it is.
    pub bytes: u64,
}

impl KeptSave {
    /// What the player calls the file ([`save_name`]).
    #[must_use]
    pub fn name(&self) -> String {
        save_name(&self.file)
    }

    /// When it was saved, on the clock `utc_offset` seconds east of UTC.
    #[must_use]
    pub fn date_text(&self, utc_offset: i32) -> String {
        let unix = i64::try_from(self.saved_millis / 1000).unwrap_or(i64::MAX);
        Civil::from_unix(unix, utc_offset).date_and_minute()
    }
}

impl SaveHistory {
    /// The copies of a game that keeps its saves in its own folder `game`.
    pub fn of_game_folder(game: impl Into<PathBuf>) -> Self {
        let root = game.into();
        let dir = root.join(format!("{SAVE_FOLDER}{HISTORY_SUFFIX}"));
        Self {
            root,
            dir,
            utc_offset: 0,
        }
    }

    /// The copies of a game whose saves are kept apart from it, in `saves` (which holds the
    /// game's `Save` folder).
    pub fn of_saves_folder(saves: impl Into<PathBuf>) -> Self {
        let root = saves.into();
        let mut dir = root.as_os_str().to_owned();
        dir.push(HISTORY_SUFFIX);
        Self {
            root,
            dir: PathBuf::from(dir),
            utc_offset: 0,
        }
    }

    /// The same copies, with days that begin where the clock `seconds` east of UTC says.
    #[must_use]
    pub fn at_utc_offset(mut self, seconds: i32) -> Self {
        self.utc_offset = seconds;
        self
    }

    /// Where the copies are.
    #[must_use]
    pub fn folder(&self) -> &Path {
        &self.dir
    }

    /// Whether `file`, as the game names it, is a save: a `.sav` file anywhere, or any file in
    /// the `Save` folder.
    #[must_use]
    pub fn keeps(file: &str) -> bool {
        let Some(parts) = parts_of(file) else {
            return false;
        };
        let Some(name) = parts.last() else {
            return false;
        };
        if is_temporary_name(name) {
            return false;
        }
        let in_save_folder = parts.len() > 1 && parts[0].eq_ignore_ascii_case(SAVE_FOLDER);
        in_save_folder || name.to_ascii_lowercase().ends_with(".sav")
    }

    /// The content of the save at `path` that writing `new` over it would lose: `None` when
    /// there is nothing to keep.
    fn about_to_lose(file: &str, path: &Path, new: &[u8]) -> Option<Earlier> {
        if !Self::keeps(file) {
            return None;
        }
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() || meta.len() > MAX_KEPT_BYTES {
            return None;
        }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                log::warn!("no copy of {file} was kept: {error}");
                return None;
            }
        };
        (bytes != new).then(|| Earlier {
            file: file.to_owned(),
            saved_millis: millis_of(&meta),
            bytes,
        })
    }

    /// Keeps `earlier` as a copy and drops the copies that are now too old. False when the
    /// newest copy already holds these bytes.
    fn keep(&self, earlier: &Earlier) -> io::Result<bool> {
        let folder = self.folder_of(&earlier.file)?;
        let copies = copies_in(&folder);
        if let Some(&(millis, _)) = copies.first()
            && fs::read(copy_path(&folder, millis)).is_ok_and(|newest| newest == earlier.bytes)
        {
            return Ok(false);
        }
        let mut millis = earlier.saved_millis;
        while copy_path(&folder, millis).exists() {
            millis += 1;
        }
        write_atomically(&copy_path(&folder, millis), &earlier.bytes)?;
        self.prune(&folder);
        Ok(true)
    }

    fn prune(&self, folder: &Path) {
        let mut days = Vec::new();
        for (at, &(millis, _)) in copies_in(folder).iter().enumerate() {
            let day = self.day_of(millis);
            let newest_of_its_day = !days.contains(&day);
            if newest_of_its_day {
                days.push(day);
            }
            let kept = at < LAST_KEPT || (newest_of_its_day && days.len() <= DAYS_KEPT);
            if !kept && let Err(error) = fs::remove_file(copy_path(folder, millis)) {
                log::warn!("an old copy of a save could not be removed: {error}");
            }
        }
    }

    fn day_of(&self, millis: u64) -> i64 {
        let unix = i64::try_from(millis / 1000).unwrap_or(i64::MAX);
        unix.saturating_add(i64::from(self.utc_offset))
            .div_euclid(86_400)
    }

    /// Every copy, the newest first.
    #[must_use]
    pub fn copies(&self) -> Vec<KeptSave> {
        let mut found = Vec::new();
        let mut folders = vec![(self.dir.clone(), String::new())];
        while let Some((folder, file)) = folders.pop() {
            folders.extend(folders_in(&folder, &file));
            if file.is_empty() {
                continue;
            }
            let copy = |(saved_millis, bytes)| KeptSave {
                file: file.clone(),
                saved_millis,
                bytes,
            };
            found.extend(copies_in(&folder).into_iter().map(copy));
        }
        found.sort_by(|a, b| {
            b.saved_millis
                .cmp(&a.saved_millis)
                .then_with(|| a.file.cmp(&b.file))
        });
        found
    }

    /// Puts `copy` back as the save it is a copy of, after keeping the save that is there now.
    /// The other files, the system data among them, stay as they are.
    ///
    /// # Errors
    ///
    /// The copy is gone, the save that is there cannot be kept (nothing is changed then), or
    /// the save cannot be written.
    pub fn restore(&self, copy: &KeptSave) -> io::Result<()> {
        let folder = self.folder_of(&copy.file)?;
        let bytes = fs::read(copy_path(&folder, copy.saved_millis))?;
        let target = parts_of(&copy.file)
            .map(|parts| self.root.join(parts.iter().collect::<PathBuf>()))
            .ok_or_else(|| io::Error::other("that is no file of the game"))?;
        match fs::metadata(&target) {
            Ok(meta) => {
                let current = fs::read(&target)?;
                if current != bytes {
                    self.keep(&Earlier {
                        file: copy.file.clone(),
                        saved_millis: millis_of(&meta),
                        bytes: current,
                    })?;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        write_save(&target, &bytes)
    }

    fn folder_of(&self, file: &str) -> io::Result<PathBuf> {
        parts_of(file)
            .map(|parts| self.dir.join(parts.iter().collect::<PathBuf>()))
            .ok_or_else(|| io::Error::other("that is no file of the game"))
    }
}

/// The names of `file` from the game folder down; `None` when it would leave that folder.
fn parts_of(file: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = file
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let inside = !parts.is_empty()
        && !file.contains(':')
        && parts.iter().all(|part| {
            matches!(
                Path::new(part).components().next(),
                Some(Component::Normal(_))
            )
        });
    inside.then_some(parts)
}

fn copy_path(folder: &Path, millis: u64) -> PathBuf {
    folder.join(format!("{millis:015}{COPY_SUFFIX}"))
}

/// The folders directly in `folder`, each with its name below `file`.
fn folders_in(folder: &Path, file: &str) -> Vec<(PathBuf, String)> {
    let below = |name: String| match file {
        "" => name,
        _ => format!("{file}/{name}"),
    };
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (entry.path(), below(name))
        })
        .collect()
}

/// The time and size of each copy directly in `folder`, the newest first.
fn copies_in(folder: &Path) -> Vec<(u64, u64)> {
    let mut copies: Vec<(u64, u64)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let millis = entry
                .file_name()
                .to_str()?
                .strip_suffix(COPY_SUFFIX)?
                .parse()
                .ok()?;
            Some((millis, entry.metadata().ok()?.len()))
        })
        .collect();
    copies.sort_unstable_by(|a, b| b.cmp(a));
    copies
}

fn millis_of(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// What a save held before it was written over.
#[derive(Debug)]
pub(crate) struct Earlier {
    file: String,
    saved_millis: u64,
    bytes: Vec<u8>,
}

/// The work of the copying thread, until its sender is dropped.
fn keep_each(history: &SaveHistory, receiver: Receiver<Earlier>) {
    for earlier in receiver {
        if let Err(error) = history.keep(&earlier) {
            log::warn!("no copy of {} was kept: {error}", earlier.file);
        }
    }
}

/// Keeps the copies of a running game on a thread of its own, so that a save waits for nothing
/// but the reading of the file it replaces. Dropping it waits for the copies still to be written.
#[derive(Debug)]
pub(crate) struct Recorder {
    history: SaveHistory,
    worker: Mutex<Option<(Sender<Earlier>, JoinHandle<()>)>>,
}

impl Recorder {
    pub(crate) fn new(history: SaveHistory) -> Self {
        Self {
            history,
            worker: Mutex::new(None),
        }
    }

    /// Reads what writing `new` to `path` would lose. Call before the write, and
    /// [`Self::record`] with the answer after it.
    pub(crate) fn before_write(&self, file: &str, path: &Path, new: &[u8]) -> Option<Earlier> {
        SaveHistory::about_to_lose(file, path, new)
    }

    /// Keeps `earlier`. A failure is logged and nothing else: it never concerns the save.
    pub(crate) fn record(&self, earlier: Earlier) {
        let mut worker = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if worker.is_none() {
            let (sender, receiver) = channel::<Earlier>();
            let history = self.history.clone();
            let spawned = std::thread::Builder::new()
                .name("save-history".to_owned())
                .spawn(move || keep_each(&history, receiver));
            match spawned {
                Ok(thread) => *worker = Some((sender, thread)),
                Err(error) => {
                    log::warn!("no copy of {} was kept: {error}", earlier.file);
                    return;
                }
            }
        }
        if let Some((sender, _)) = worker.as_ref()
            && sender.send(earlier).is_err()
        {
            log::warn!("no copy of a save was kept: its writer has stopped");
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let worker = self
            .worker
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some((sender, thread)) = worker {
            drop(sender);
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests;
