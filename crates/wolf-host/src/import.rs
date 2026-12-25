//! Adding a game from a place the engine cannot walk with `std::fs`: the
//! system's file picker hands out entries one at a time, each costing a round
//! trip to a provider, so a game is copied once into a folder of its own and
//! played from there.
//!
//! Only what the game needs is copied (`sideload::import_plan`): the `Data`
//! folder's files below `Data/` (or a bare `Data.wolf` at the top), the fonts
//! beside it, and the icon as a small sidecar. Executables, readmes and
//! editor files stay behind. The copy goes to a hidden `.importing-<slug>`
//! folder that becomes `<slug>` in one rename, so the library never lists half
//! a game; a failure or a cancel deletes it. Nothing is decoded: `.wolf`
//! archives are copied as they are shipped.
//!
//! This module knows no platform: the entries come from a [`GameSource`], a picked folder's
//! provider or a `.zip` archive ([`crate::zip_source::ZipSource`]), whose needed entries are
//! inflated once into the same folder.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use wolf_parsers::extract_pe_icon;

use crate::containers::ArchiveNames;
use crate::importer::{DuplicateKind, DuplicateMatch};
use crate::refusal::Refusal;
use crate::sideload::{
    ICON_ICO, ICON_PNG, game_count, game_exe_version, import_plan_reading,
    refusal_for_paths_reading,
};

/// The most entries a listing may hold. A bigger one is a whole storage, not
/// a game, and walking it would take minutes.
pub const MAX_ENTRIES: usize = 200_000;

/// The folder an import is copied into before it is renamed.
fn importing_name(slug: &str) -> String {
    format!(".importing-{slug}")
}

/// The copy buffer's size.
const CHUNK: usize = 256 * 1024;

pub use crate::game_source::{GameSource, SourceEntry};

/// How far an import is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    /// Files copied so far.
    pub files_done: usize,
    /// Files to copy in all.
    pub files_total: usize,
    /// Bytes copied so far.
    pub bytes_done: u64,
    /// Bytes to copy in all.
    pub bytes_total: u64,
}

/// What an import is run with.
pub struct ImportOptions<'a> {
    /// How many files are copied at once. A provider answers each open with
    /// a delay, so more than one helps; at least one is used.
    pub workers: usize,
    /// Set from any thread to stop the import and delete its partial copy.
    pub cancel: &'a AtomicBool,
    /// The free bytes on the volume holding a folder, if the platform can
    /// tell; the import is refused when they are fewer than it needs.
    pub free_bytes: &'a (dyn Fn(&Path) -> Option<u64> + Sync),
}

/// Why a game was not added. `Display` is for the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// The game cannot be played ([`crate::sideload::refusal_for_paths`]).
    Refused(Refusal),
    /// The source holds no WOLF game.
    NoGame,
    /// The source holds several games.
    ManyGames,
    /// The source lists more than [`MAX_ENTRIES`] files.
    TooManyFiles,
    /// A game of this name is in the library already.
    AlreadyAdded(String),
    /// The device has too little room for the copy.
    NoSpace {
        /// Bytes the copy needs.
        needed: u64,
        /// Bytes the device has free.
        free: u64,
    },
    /// The game is one of the library already, or another version of one: nothing was written,
    /// and the player is asked what to do ([`crate::importer::DuplicateChoice`]).
    Duplicate(Box<DuplicateMatch>),
    /// The player cancelled.
    Cancelled,
    /// The source or the storage failed.
    Failed(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::NoGame => {
                f.write_str("No WOLF RPG game found there. Pick the game's own folder.")
            }
            Self::ManyGames => {
                f.write_str("There is more than one game there. Pick the game's own folder.")
            }
            Self::TooManyFiles => write!(
                f,
                "That folder holds more than {MAX_ENTRIES} files. Pick the game's own folder."
            ),
            Self::AlreadyAdded(slug) => {
                write!(f, "\"{slug}\" is already added. Remove it first.")
            }
            Self::NoSpace { needed, free } => write!(
                f,
                "Not enough free space: the game needs {} and {} is free.",
                size_text(*needed),
                size_text(*free)
            ),
            Self::Duplicate(found) => match found.kind {
                DuplicateKind::Exact => write!(
                    f,
                    "This exact game is already in your library as '{}'.",
                    found.existing_title
                ),
                DuplicateKind::SameTitle => write!(
                    f,
                    "'{}' is already in your library (saves & patches use slug '{}').",
                    found.existing_title, found.existing_slug
                ),
            },
            Self::Cancelled => f.write_str("Cancelled."),
            Self::Failed(why) => write!(f, "The game could not be added: {why}"),
        }
    }
}

impl std::error::Error for ImportError {}

/// `bytes` in megabytes, rounded up, for a message.
pub(crate) fn size_text(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

/// A slug is one plain folder name.
fn check_slug(slug: &str) -> Result<(), ImportError> {
    if slug.is_empty() || slug.starts_with('.') || slug.contains(['/', '\\']) {
        return Err(failed(format!("\"{slug}\" is no folder name")));
    }
    Ok(())
}

pub(crate) fn failed(error: impl fmt::Display) -> ImportError {
    ImportError::Failed(error.to_string())
}

/// Copies the game in `source` to `dest_root/<slug>`, the folder
/// [`crate::sideload::locate_game_dir`] reads. Returns that folder.
///
/// `progress` is called as bytes arrive, from any of the workers but one call at
/// a time, and its counts never go down. It should return quickly, as the
/// workers wait for it. The folder
/// is renamed into place only once everything is copied; on any error or a
/// cancel the partial copy is deleted.
///
/// # Errors
///
/// See [`ImportError`].
pub fn import_game(
    source: &dyn GameSource,
    dest_root: &Path,
    slug: &str,
    options: &ImportOptions,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, ImportError> {
    import_game_reading(
        source,
        dest_root,
        slug,
        options,
        ArchiveNames::BUILTIN,
        progress,
    )
}

/// [`import_game`] for a front end whose registry reads the archive names `names`: their games
/// are not refused ([`refusal_for_paths_reading`]) and their archives are copied
/// ([`import_plan_reading`]).
///
/// # Errors
///
/// See [`ImportError`].
pub fn import_game_reading(
    source: &dyn GameSource,
    dest_root: &Path,
    slug: &str,
    options: &ImportOptions,
    names: ArchiveNames<'_>,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, ImportError> {
    import_into(source, dest_root, slug, false, options, names, progress)
}

/// [`import_game`] for a game that is in the library already: the new copy is made in the hidden
/// staging folder as usual, and replaces `dest_root/<folder>` in two renames (the old folder is
/// set aside, the new one put in its place, the old one deleted), so that a failure or a cancel
/// leaves the old game as it was. Only that folder is touched: the saves, the patches, the
/// favorite mark and the details of the game are kept elsewhere, under its slug, and stay. When
/// there is no such folder (the game was a `.zip`), the copy is simply put there.
///
/// # Errors
///
/// See [`ImportError`].
pub fn import_game_replacing(
    source: &dyn GameSource,
    dest_root: &Path,
    folder: &str,
    options: &ImportOptions,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, ImportError> {
    import_game_replacing_reading(
        source,
        dest_root,
        folder,
        options,
        ArchiveNames::BUILTIN,
        progress,
    )
}

/// [`import_game_replacing`] reading the archive names `names` ([`import_game_reading`]).
///
/// # Errors
///
/// See [`ImportError`].
pub fn import_game_replacing_reading(
    source: &dyn GameSource,
    dest_root: &Path,
    folder: &str,
    options: &ImportOptions,
    names: ArchiveNames<'_>,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, ImportError> {
    import_into(source, dest_root, folder, true, options, names, progress)
}

/// The folder an old game is set aside in while its replacement is renamed into place.
fn replaced_name(slug: &str) -> String {
    format!(".replaced-{slug}")
}

fn import_into(
    source: &dyn GameSource,
    dest_root: &Path,
    slug: &str,
    replace: bool,
    options: &ImportOptions,
    names: ArchiveNames<'_>,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, ImportError> {
    check_slug(slug)?;
    let target = dest_root.join(slug);
    if target.exists() && !replace {
        return Err(ImportError::AlreadyAdded(slug.to_owned()));
    }
    let entries = source.list().map_err(ImportError::Failed)?;
    if entries.len() > MAX_ENTRIES {
        return Err(ImportError::TooManyFiles);
    }
    let paths: Vec<String> = entries.iter().map(|entry| entry.path.clone()).collect();
    if let Some(refusal) = refusal_for_paths_reading(&paths, names) {
        return Err(ImportError::Refused(refusal));
    }
    let plan = import_plan_reading(&paths, names).ok_or(ImportError::NoGame)?;
    if game_count(&paths) > 1 {
        return Err(ImportError::ManyGames);
    }
    let total = Progress {
        files_total: plan.copies.len(),
        bytes_total: plan
            .copies
            .iter()
            .map(|(index, _)| entries[*index].size)
            .sum(),
        ..Progress::default()
    };
    std::fs::create_dir_all(dest_root).map_err(failed)?;
    if let Some(free) = (options.free_bytes)(dest_root)
        && free < total.bytes_total
    {
        return Err(ImportError::NoSpace {
            needed: total.bytes_total,
            free,
        });
    }

    let staging = dest_root.join(importing_name(slug));
    // A copy a crash left behind.
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(failed)?;
    write_icon_sidecar(source, &staging, &plan, &entries);
    // Before the copy: a record among the game's files replaces this one.
    write_exe_version_record(source, &staging, &plan);
    let result = copy_into(
        source,
        &staging,
        &plan.copies,
        &entries,
        total,
        options,
        progress,
    )
    .and_then(|()| put_in_place(&staging, &target, &replaced_name(slug), replace));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result.map(|()| target)
}

/// Renames `staging` to `target`; when `replace` and `target` is there, that is set aside as
/// `aside` first and deleted after, or put back when the rename fails.
fn put_in_place(
    staging: &Path,
    target: &Path,
    aside: &str,
    replace: bool,
) -> Result<(), ImportError> {
    if !(replace && target.exists()) {
        return std::fs::rename(staging, target).map_err(failed);
    }
    let aside = target.with_file_name(aside);
    // A folder a crash left behind.
    let _ = std::fs::remove_dir_all(&aside);
    std::fs::rename(target, &aside).map_err(failed)?;
    if let Err(error) = std::fs::rename(staging, target) {
        let _ = std::fs::rename(&aside, target);
        return Err(failed(error));
    }
    // The old game's files are only taking room now; the swap is done.
    let _ = std::fs::remove_dir_all(&aside);
    Ok(())
}

/// The copy itself, into the empty folder `staging`: each of `copies` (an index into `entries`
/// and a destination relative to `staging`) is written by `options.workers` threads at once.
/// The files are taken in the order of the source, whatever the order of `copies`: a solid
/// archive is decoded forward, so a file that comes late must not be asked for before one that
/// comes early. Shared with the patch import ([`crate::patches`]).
pub(crate) fn copy_into(
    source: &dyn GameSource,
    staging: &Path,
    copies: &[(usize, String)],
    entries: &[SourceEntry],
    total: Progress,
    options: &ImportOptions,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(), ImportError> {
    // `import_plan` takes plain relative names only; this holds a name that is not to the
    // staging folder, whatever the plan is.
    if let Some((_, relative)) = copies.iter().find(|(_, relative)| {
        Path::new(relative)
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
    }) {
        return Err(failed(format!(
            "\"{relative}\" is not a name inside the game"
        )));
    }

    let mut in_source_order: Vec<&(usize, String)> = copies.iter().collect();
    in_source_order.sort_by_key(|(index, _)| *index);
    let next = AtomicUsize::new(0);
    let first_error: Mutex<Option<ImportError>> = Mutex::new(None);
    let stop = AtomicBool::new(false);
    let done = Mutex::new(Progress {
        files_done: 0,
        bytes_done: 0,
        ..total
    });
    // Counting and publishing are one step: two workers that counted in one
    // order must not publish in the other.
    let report = |files: usize, bytes: u64| {
        let mut done = done.lock().unwrap_or_else(|e| e.into_inner());
        done.files_done += files;
        done.bytes_done += bytes;
        progress(*done);
    };
    report(0, 0);
    let work = || {
        loop {
            if stop.load(Ordering::Relaxed) || options.cancel.load(Ordering::Relaxed) {
                return;
            }
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some((index, relative)) = in_source_order.get(at).copied() else {
                return;
            };
            let copied = copy_file(source, *index, &staging.join(relative), |chunk| {
                report(0, chunk);
                !(stop.load(Ordering::Relaxed) || options.cancel.load(Ordering::Relaxed))
            });
            match copied {
                Ok(true) => report(1, 0),
                Ok(false) => return,
                Err(error) => {
                    stop.store(true, Ordering::Relaxed);
                    let mut slot = first_error.lock().unwrap_or_else(|e| e.into_inner());
                    slot.get_or_insert_with(|| {
                        failed(format!("{}: {error}", entries[*index].path))
                    });
                    return;
                }
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..options.workers.max(1) {
            scope.spawn(work);
        }
        work();
    });
    if let Some(error) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(error);
    }
    if options.cancel.load(Ordering::Relaxed) {
        return Err(ImportError::Cancelled);
    }
    Ok(())
}

/// Copies entry `index` to `destination`, calling `more` with the size of
/// each chunk written; it answers whether to go on. `Ok(false)` when it said
/// no.
fn copy_file(
    source: &dyn GameSource,
    index: usize,
    destination: &Path,
    more: impl Fn(u64) -> bool,
) -> io::Result<bool> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut input = source.open(index)?;
    let mut output = std::fs::File::create(destination)?;
    let mut buffer = vec![0; CHUNK];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            output.flush()?;
            return Ok(true);
        }
        output.write_all(&buffer[..read])?;
        if !more(read as u64) {
            return Ok(false);
        }
    }
}

/// Stores the game's icon in `staging` for the scanner: an image as
/// `icon.png`, a loose `.ico` of the author (`Game.ico`) as it is as `icon.ico`, the icon inside
/// an executable as `icon.ico`. The executable is read here and not copied. A game with no
/// readable icon gets none.
fn write_icon_sidecar(
    source: &dyn GameSource,
    staging: &Path,
    plan: &crate::sideload::ImportPlan,
    entries: &[SourceEntry],
) {
    for icon in &plan.icons {
        let Some(bytes) = read_all(source, icon.index) else {
            continue;
        };
        let (name, bytes) = if icon.executable {
            match extract_pe_icon(&bytes) {
                Some(ico) => (ICON_ICO, ico),
                None => continue,
            }
        } else if entries.get(icon.index).is_some_and(|entry| {
            crate::sideload::is_icon_ico(entry.path.rsplit('/').next().unwrap_or(""))
        }) {
            // Kept byte for byte: the author's icon, not an extract of the executable.
            (ICON_ICO, bytes)
        } else {
            (ICON_PNG, bytes)
        };
        if std::fs::write(staging.join(name), bytes).is_ok() {
            return;
        }
    }
}

/// Stores the version of the game's executable in `staging`, where the loader reads it: the
/// executable is read here and not copied, and the version decides the number the game's
/// saves carry. A game with no readable version gets no record.
fn write_exe_version_record(
    source: &dyn GameSource,
    staging: &Path,
    plan: &crate::sideload::ImportPlan,
) {
    let version = plan
        .executables
        .iter()
        .find_map(|&index| game_exe_version(&read_all(source, index)?));
    let Some(version) = version else {
        return;
    };
    let record = staging.join(&plan.record);
    let written = record
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&record, version.to_record()));
    if let Err(error) = written {
        log::warn!(
            "{}: the version record was not written: {error}",
            record.display()
        );
    }
}

fn read_all(source: &dyn GameSource, index: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    source.open(index).ok()?.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Sources built in memory, for the tests here and the front ends'.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::{GameSource, SourceEntry};
    use std::io::{self, Cursor, Read};
    use std::sync::Mutex;

    /// What is called with the path of an entry as it is opened.
    pub type OpenHook = Box<dyn Fn(&str) + Send + Sync>;

    /// A source of `(path, content)` files held in memory.
    #[derive(Default)]
    pub struct MemorySource {
        files: Vec<(String, Vec<u8>)>,
        /// An entry whose open fails.
        pub fail_on: Option<String>,
        /// Called with the path of each entry opened.
        pub on_open: Option<OpenHook>,
        opened: Mutex<Vec<String>>,
    }

    impl MemorySource {
        /// Creates a source that serves `files`, as `(path, bytes)` pairs.
        pub fn new(files: &[(&str, &[u8])]) -> Self {
            Self {
                files: files
                    .iter()
                    .map(|(path, bytes)| ((*path).to_owned(), bytes.to_vec()))
                    .collect(),
                ..Self::default()
            }
        }

        /// The paths opened so far, in order.
        pub fn opened(&self) -> Vec<String> {
            self.opened.lock().unwrap().clone()
        }
    }

    impl GameSource for MemorySource {
        fn list(&self) -> Result<Vec<SourceEntry>, String> {
            Ok(self
                .files
                .iter()
                .map(|(path, bytes)| SourceEntry {
                    path: path.clone(),
                    size: bytes.len() as u64,
                })
                .collect())
        }

        fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
            let (path, bytes) = self
                .files
                .get(index)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such entry"))?;
            self.opened.lock().unwrap().push(path.clone());
            if let Some(hook) = &self.on_open {
                hook(path);
            }
            if self.fail_on.as_deref() == Some(path) {
                return Err(io::Error::other("the provider gave up"));
            }
            Ok(Box::new(Cursor::new(bytes.clone())))
        }
    }
}

#[cfg(test)]
mod tests;
