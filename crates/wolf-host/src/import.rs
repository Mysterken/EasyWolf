// crates/wolf-host/src/import.rs
//! Adding a game from a place the engine cannot walk with `std::fs`: the
//! system's file picker hands out entries one at a time, each costing a round
//! trip to a provider, so a game is copied once into a folder of its own and
//! played from there.
//!
//! Only what the game needs is copied ([`sideload::import_plan`]): the `Data`
//! folder's files below `Data/` (or a bare `Data.wolf` at the top), the fonts
//! beside it, and the icon as a small sidecar. Executables, readmes and
//! editor files stay behind. The copy goes to a hidden `.importing-<slug>`
//! folder that becomes `<slug>` in one rename, so the library never lists half
//! a game; a failure or a cancel deletes it. Nothing is decoded: `.wolf`
//! archives are copied as they are shipped.
//!
//! This module knows no platform: the entries come from a [`GameSource`].

use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use wolf_parsers::extract_pe_icon;

use crate::refusal::Refusal;
use crate::sideload::{
    GameDescriptor, ICON_ICO, ICON_PNG, game_count, import_plan, refusal_for_paths,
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

/// One file of a source: its place in the picked folder and its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    /// `/` separated, relative to the picked folder.
    pub path: String,
    /// The size the provider reports; 0 when it does not.
    pub size: u64,
}

/// Files that can be listed and opened one by one.
pub trait GameSource: Sync {
    /// The files of the source, in a fixed order that [`GameSource::open`]
    /// indexes. A source may stop listing after [`MAX_ENTRIES`] + 1 entries.
    ///
    /// # Errors
    ///
    /// The source cannot be read; the message is for the player.
    fn list(&self) -> Result<Vec<SourceEntry>, String>;

    /// The content of entry `index` of the listing, read from the start.
    ///
    /// # Errors
    ///
    /// The file cannot be opened.
    fn open(&self, index: usize) -> io::Result<Box<dyn Read>>;
}

/// How far an import is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub files_done: usize,
    pub files_total: usize,
    pub bytes_done: u64,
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
    /// The game cannot be played ([`refusal_for_paths`]).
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
    NoSpace { needed: u64, free: u64 },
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
            Self::Cancelled => f.write_str("Cancelled."),
            Self::Failed(why) => write!(f, "The game could not be added: {why}"),
        }
    }
}

impl std::error::Error for ImportError {}

/// `bytes` in megabytes, rounded up, for a message.
fn size_text(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

/// A slug is one plain folder name.
fn check_slug(slug: &str) -> Result<(), ImportError> {
    if slug.is_empty() || slug.starts_with('.') || slug.contains(['/', '\\']) {
        return Err(failed(format!("\"{slug}\" is no folder name")));
    }
    Ok(())
}

fn failed(error: impl fmt::Display) -> ImportError {
    ImportError::Failed(error.to_string())
}

/// Copies the game in `source` to `dest_root/<slug>`, the folder
/// [`crate::sideload::locate_game_dir`] reads. Returns that folder.
///
/// `progress` is called as bytes arrive, from any of the workers. The folder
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
    check_slug(slug)?;
    let target = dest_root.join(slug);
    if target.exists() {
        return Err(ImportError::AlreadyAdded(slug.to_owned()));
    }
    let entries = source.list().map_err(ImportError::Failed)?;
    if entries.len() > MAX_ENTRIES {
        return Err(ImportError::TooManyFiles);
    }
    let paths: Vec<String> = entries.iter().map(|entry| entry.path.clone()).collect();
    if let Some(refusal) = refusal_for_paths(&paths) {
        return Err(ImportError::Refused(refusal));
    }
    let plan = import_plan(&paths).ok_or(ImportError::NoGame)?;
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
    let result = copy_into(source, &staging, &plan, &entries, total, options, progress)
        .and_then(|()| std::fs::rename(&staging, &target).map_err(failed));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result.map(|()| target)
}

/// Copies the `.zip` archive in `source` (its one entry) unchanged to
/// `dest_root/<slug>.zip`: the library lists and plays zips as they are.
/// Returns that file. Like [`import_game`], the copy goes to a hidden name
/// first and is renamed; an error, a cancel or an archive with no WOLF game
/// in it deletes it.
///
/// # Errors
///
/// See [`ImportError`].
pub fn import_zip(
    source: &dyn GameSource,
    dest_root: &Path,
    slug: &str,
    options: &ImportOptions,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<PathBuf, ImportError> {
    check_slug(slug)?;
    let target = dest_root.join(format!("{slug}.zip"));
    if target.exists() {
        return Err(ImportError::AlreadyAdded(slug.to_owned()));
    }
    let entries = source.list().map_err(ImportError::Failed)?;
    let [entry] = entries.as_slice() else {
        return Err(failed("pick one .zip file"));
    };
    let total = Progress {
        files_total: 1,
        bytes_total: entry.size,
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
    let staging = dest_root.join(format!("{}.zip", importing_name(slug)));
    let _ = std::fs::remove_file(&staging);
    progress(total);
    let bytes_done = std::cell::Cell::new(0);
    let copied = copy_file(source, 0, &staging, |chunk| {
        bytes_done.set(bytes_done.get() + chunk);
        progress(Progress {
            bytes_done: bytes_done.get(),
            ..total
        });
        !options.cancel.load(Ordering::Relaxed)
    });
    let result = match copied {
        Err(error) => Err(failed(format!("{}: {error}", entry.path))),
        Ok(false) => Err(ImportError::Cancelled),
        Ok(true) if options.cancel.load(Ordering::Relaxed) => Err(ImportError::Cancelled),
        Ok(true) if GameDescriptor::from_zip(&staging).is_none() => {
            Err(failed("that file holds no WOLF RPG game"))
        }
        Ok(true) => std::fs::rename(&staging, &target).map_err(failed),
    };
    if result.is_err() {
        let _ = std::fs::remove_file(&staging);
    } else {
        progress(Progress {
            files_done: 1,
            bytes_done: total.bytes_total,
            ..total
        });
    }
    result.map(|()| target)
}

/// The copy itself, into the empty folder `staging`.
fn copy_into(
    source: &dyn GameSource,
    staging: &Path,
    plan: &crate::sideload::ImportPlan,
    entries: &[SourceEntry],
    total: Progress,
    options: &ImportOptions,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(), ImportError> {
    write_icon_sidecar(source, staging, plan);

    let (next, files_done, bytes_done) =
        (AtomicUsize::new(0), AtomicUsize::new(0), AtomicU64::new(0));
    let first_error: Mutex<Option<ImportError>> = Mutex::new(None);
    let stop = AtomicBool::new(false);
    let report = |files: usize, bytes: u64| {
        progress(Progress {
            files_done: files,
            bytes_done: bytes,
            ..total
        });
    };
    report(0, 0);
    let work = || {
        loop {
            if stop.load(Ordering::Relaxed) || options.cancel.load(Ordering::Relaxed) {
                return;
            }
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some((index, relative)) = plan.copies.get(at) else {
                return;
            };
            let copied = copy_file(source, *index, &staging.join(relative), |chunk| {
                let bytes = bytes_done.fetch_add(chunk, Ordering::Relaxed) + chunk;
                report(files_done.load(Ordering::Relaxed), bytes);
                !(stop.load(Ordering::Relaxed) || options.cancel.load(Ordering::Relaxed))
            });
            match copied {
                Ok(true) => {
                    let files = files_done.fetch_add(1, Ordering::Relaxed) + 1;
                    report(files, bytes_done.load(Ordering::Relaxed));
                }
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
/// `icon.png`, the icon inside an executable as `icon.ico`. The executable is
/// read here and not copied. A game with no readable icon gets none.
fn write_icon_sidecar(source: &dyn GameSource, staging: &Path, plan: &crate::sideload::ImportPlan) {
    for icon in &plan.icons {
        let Some(bytes) = read_all(source, icon.index) else {
            continue;
        };
        let (name, bytes) = if icon.executable {
            match extract_pe_icon(&bytes) {
                Some(ico) => (ICON_ICO, ico),
                None => continue,
            }
        } else {
            (ICON_PNG, bytes)
        };
        if std::fs::write(staging.join(name), bytes).is_ok() {
            return;
        }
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
mod tests {
    use super::test_support::MemorySource;
    use super::*;
    use crate::sideload::locate_game_dir;
    use pretty_assertions::assert_eq;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;
    use wolf_parsers::pe_icon::fixture::synthetic_pe;

    /// A fresh empty directory under the system temp folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-host-import-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The blank project's `Game.dat`, titled "New Game" (checked in).
    fn game_dat() -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../wolf-parsers/tests/fixtures/blank_project/Data/BasicData/Game.dat"),
        )
        .unwrap()
    }

    fn png(shade: u8) -> Vec<u8> {
        let mut out = Vec::new();
        image::write_buffer_with_format(
            &mut io::Cursor::new(&mut out),
            &[shade; 4 * 4 * 4],
            4,
            4,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .unwrap();
        out
    }

    /// A game folder as shipped, with the clutter around it.
    fn shipped(dat: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("Fixture Game/Data/BasicData/Game.dat".into(), dat.to_vec()),
            ("Fixture Game/Data/MapData/a.mps".into(), b"map".to_vec()),
            ("Fixture Game/Data/Pictures/p.png".into(), b"pic".to_vec()),
            ("Fixture Game/Game.exe".into(), b"MZ".to_vec()),
            ("Fixture Game/Game.ini".into(), b"[ini]".to_vec()),
            ("Fixture Game/readme.txt".into(), b"read me".to_vec()),
            ("Fixture Game/Font.ttf".into(), b"font".to_vec()),
            ("Fixture Game/Editor/Editor.exe".into(), b"MZ".to_vec()),
            ("Fixture Game/Editor/notes.txt".into(), b"n".to_vec()),
        ];
        files.sort();
        files
    }

    fn memory(files: &[(String, Vec<u8>)]) -> MemorySource {
        let borrowed: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
            .collect();
        MemorySource::new(&borrowed)
    }

    const ROOMY: &(dyn Fn(&Path) -> Option<u64> + Sync) = &|_| Some(u64::MAX);

    fn run(source: &MemorySource, dest: &Path, slug: &str) -> Result<PathBuf, ImportError> {
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 4,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        import_game(source, dest, slug, &options, &|_| {})
    }

    fn files_below(dir: &Path) -> Vec<String> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                if entry.file_type().unwrap().is_dir() {
                    walk(&entry.path(), &format!("{name}/"), out);
                } else {
                    out.push(name);
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, "", &mut out);
        out.sort();
        out
    }

    #[test]
    fn only_the_files_the_game_needs_are_written() {
        let temp = TempDir::new();
        let source = memory(&shipped(&game_dat()));
        let target = run(&source, &temp.0, "fixture-game").unwrap();
        assert_eq!(target, temp.0.join("fixture-game"));
        assert_eq!(
            files_below(&target),
            vec![
                "Data/BasicData/Game.dat",
                "Data/MapData/a.mps",
                "Data/Pictures/p.png",
                "Font.ttf",
            ]
        );
        // The executable of the game is read for its icon (none here) and never copied.
        assert!(!source.opened().iter().any(|path| path.contains("readme")));
        assert!(!source.opened().iter().any(|path| path.contains("Editor")));
        // Only the copy is left in the library folder.
        assert_eq!(
            std::fs::read_dir(&temp.0).unwrap().count(),
            1,
            "no staging folder remains"
        );
    }

    #[test]
    fn the_imported_folder_describes_the_same_game_as_the_source() {
        let temp = TempDir::new();
        let mut files = shipped(&game_dat());
        files.push(("Fixture Game/icon.png".into(), png(200)));
        let source_dir = temp.0.join("source");
        for (path, bytes) in &files {
            let at = source_dir.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, bytes).unwrap();
        }
        let original = GameDescriptor::from_dir(&source_dir.join("Fixture Game")).unwrap();
        let slug = original.slug.clone();
        let library = temp.0.join("library");
        let target = run(&memory(&files), &library, &slug).unwrap();
        let imported = GameDescriptor::from_dir(&target).unwrap();
        assert_eq!(imported.title, original.title);
        assert_eq!(imported.slug, original.slug);
        assert_eq!(imported.icon, original.icon);
        assert!(imported.icon.is_some());
        assert_eq!(imported.source_path, library.join("fixture-game"));
        assert!(locate_game_dir(&target).is_some());
    }

    #[test]
    fn an_icon_inside_the_executable_becomes_a_sidecar_and_the_executable_is_not_copied() {
        let temp = TempDir::new();
        let mut files = shipped(&game_dat());
        let exe = synthetic_pe(&png(90), 4, 4);
        files.retain(|(path, _)| path != "Fixture Game/Game.exe");
        files.push(("Fixture Game/Game.exe".into(), exe.clone()));
        let source_dir = temp.0.join("source");
        for (path, bytes) in &files {
            let at = source_dir.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, bytes).unwrap();
        }
        let original = GameDescriptor::from_dir(&source_dir.join("Fixture Game")).unwrap();
        assert!(original.icon.is_some());
        let target = run(&memory(&files), &temp.0.join("library"), "fixture-game").unwrap();
        assert!(
            !files_below(&target)
                .iter()
                .any(|path| path.ends_with(".exe"))
        );
        assert!(files_below(&target).contains(&"icon.ico".to_owned()));
        assert_eq!(
            GameDescriptor::from_dir(&target).unwrap().icon,
            original.icon
        );
    }

    #[test]
    fn a_bare_data_wolf_is_copied_beside_its_siblings_and_not_decoded() {
        let temp = TempDir::new();
        let source = MemorySource::new(&[
            ("Pick/Data.wolf", b"archive bytes"),
            ("Pick/Data2.wolf", b"more"),
            ("Pick/Game.exe", b"MZ"),
            ("Pick/readme.txt", b"x"),
        ]);
        let target = run(&source, &temp.0, "pick").unwrap();
        assert_eq!(files_below(&target), vec!["Data.wolf", "Data2.wolf"]);
        assert_eq!(
            std::fs::read(target.join("Data.wolf")).unwrap(),
            b"archive bytes"
        );
        assert!(locate_game_dir(&target).is_some());
    }

    #[test]
    fn a_failing_entry_removes_the_partial_folder() {
        let temp = TempDir::new();
        let mut source = memory(&shipped(&game_dat()));
        source.fail_on = Some("Fixture Game/Data/MapData/a.mps".into());
        let error = run(&source, &temp.0, "fixture-game").unwrap_err();
        assert!(
            matches!(&error, ImportError::Failed(why) if why.contains("a.mps")),
            "{error}"
        );
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
        assert!(!temp.0.join("fixture-game").exists());
    }

    #[test]
    fn cancelling_removes_the_partial_folder() {
        let temp = TempDir::new();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut source = memory(&shipped(&game_dat()));
        let flag = cancel.clone();
        source.on_open = Some(Box::new(move |path| {
            if path.ends_with("a.mps") {
                flag.store(true, Ordering::Relaxed);
            }
        }));
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = import_game(&source, &temp.0, "fixture-game", &options, &|_| {}).unwrap_err();
        assert_eq!(error, ImportError::Cancelled);
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    #[test]
    fn a_protected_layout_is_refused_with_the_refusal_wording() {
        let temp = TempDir::new();
        let source = MemorySource::new(&[
            ("Pro Game/GamePro.exe", b"MZ"),
            ("Pro Game/Data.bin", b"locked"),
        ]);
        let error = run(&source, &temp.0, "pro-game").unwrap_err();
        assert_eq!(error, ImportError::Refused(Refusal::Protected));
        assert_eq!(error.to_string(), Refusal::Protected.to_string());
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    #[test]
    fn a_source_with_no_game_says_to_pick_the_games_own_folder() {
        let temp = TempDir::new();
        let source = MemorySource::new(&[("Docs/readme.txt", b"x"), ("Docs/pic.png", b"y")]);
        let error = run(&source, &temp.0, "docs").unwrap_err();
        assert_eq!(error, ImportError::NoGame);
        assert!(error.to_string().contains("game's own folder"));
    }

    #[test]
    fn a_source_with_two_games_says_to_pick_the_games_own_folder() {
        let temp = TempDir::new();
        let dat = game_dat();
        let source = MemorySource::new(&[
            ("Games/One/Data/BasicData/Game.dat", &dat),
            ("Games/One/Game.exe", b"MZ"),
            ("Games/Two/Data/BasicData/Game.dat", &dat),
            ("Games/Two/Game.exe", b"MZ"),
        ]);
        let error = run(&source, &temp.0, "one").unwrap_err();
        assert_eq!(error, ImportError::ManyGames);
        assert!(error.to_string().contains("game's own folder"));
    }

    #[test]
    fn an_editor_copy_of_the_data_folder_is_not_a_second_game() {
        let temp = TempDir::new();
        let dat = game_dat();
        let source = MemorySource::new(&[
            ("Game/Data/BasicData/Game.dat", &dat),
            ("Game/Data-empty/BasicData/Game.dat", &dat),
            ("Game/Game.exe", b"MZ"),
            ("Game/AutoBackup/Data/BasicData/Game.dat", &dat),
        ]);
        assert!(run(&source, &temp.0, "game").is_ok());
    }

    #[test]
    fn a_short_disk_is_an_error_before_anything_is_copied() {
        let temp = TempDir::new();
        let source = memory(&shipped(&game_dat()));
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: &|_| Some(10),
        };
        let error = import_game(&source, &temp.0, "fixture-game", &options, &|_| {}).unwrap_err();
        assert!(matches!(error, ImportError::NoSpace { free: 10, .. }));
        assert!(error.to_string().contains("free space"));
        assert!(source.opened().is_empty());
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    #[test]
    fn a_listing_past_the_entry_cap_is_refused() {
        let temp = TempDir::new();
        let names: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("Storage/f{i}")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &[][..])).collect();
        let error = run(&MemorySource::new(&files), &temp.0, "storage").unwrap_err();
        assert_eq!(error, ImportError::TooManyFiles);
        assert!(error.to_string().contains("game's own folder"));

        // The cap itself is allowed to be listed (no game, but not too many).
        let files = &files[..MAX_ENTRIES];
        let error = run(&MemorySource::new(files), &temp.0, "storage").unwrap_err();
        assert_eq!(error, ImportError::NoGame);
    }

    #[test]
    fn a_game_added_already_is_refused_and_left_alone() {
        let temp = TempDir::new();
        let source = memory(&shipped(&game_dat()));
        run(&source, &temp.0, "fixture-game").unwrap();
        let before = files_below(&temp.0);
        let error = run(&source, &temp.0, "fixture-game").unwrap_err();
        assert_eq!(error, ImportError::AlreadyAdded("fixture-game".into()));
        assert_eq!(
            error.to_string(),
            "\"fixture-game\" is already added. Remove it first."
        );
        assert_eq!(files_below(&temp.0), before);
    }

    #[test]
    fn a_staging_folder_left_by_a_crash_does_not_block_a_new_import() {
        let temp = TempDir::new();
        std::fs::create_dir_all(temp.0.join(".importing-fixture-game/Data")).unwrap();
        std::fs::write(temp.0.join(".importing-fixture-game/Data/stale"), b"x").unwrap();
        let source = memory(&shipped(&game_dat()));
        let target = run(&source, &temp.0, "fixture-game").unwrap();
        assert!(
            !files_below(&target)
                .iter()
                .any(|path| path.contains("stale"))
        );
        assert!(!temp.0.join(".importing-fixture-game").exists());
    }

    #[test]
    fn progress_counts_files_and_bytes_up_to_the_totals() {
        let temp = TempDir::new();
        let files = shipped(&game_dat());
        let source = memory(&files);
        let seen = Mutex::new(Vec::new());
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        import_game(&source, &temp.0, "fixture-game", &options, &|p| {
            seen.lock().unwrap().push(p);
        })
        .unwrap();
        let seen = seen.into_inner().unwrap();
        let wanted: u64 = files
            .iter()
            .filter(|(path, _)| {
                !path.ends_with(".exe") && !path.ends_with(".ini") && !path.ends_with(".txt")
            })
            .map(|(_, bytes)| bytes.len() as u64)
            .sum();
        let last = seen.last().unwrap();
        assert_eq!(
            *last,
            Progress {
                files_done: 4,
                files_total: 4,
                bytes_done: wanted,
                bytes_total: wanted,
            }
        );
        assert_eq!(seen[0].files_done, 0);
        assert!(
            seen.windows(2)
                .all(|pair| pair[0].bytes_done <= pair[1].bytes_done)
        );
    }

    #[test]
    fn hidden_names_and_unusable_slugs_are_refused() {
        let temp = TempDir::new();
        let source = memory(&shipped(&game_dat()));
        for slug in ["", ".hidden", "a/b", "a\\b"] {
            assert!(matches!(
                run(&source, &temp.0, slug),
                Err(ImportError::Failed(_))
            ));
        }
    }

    #[test]
    fn a_zip_is_copied_unchanged_as_one_file() {
        let temp = TempDir::new();
        let archive = crate::sideload::test_support::zip(&[
            (b"Sample/Data/BasicData/Game.dat", &game_dat(), true),
            (b"Sample/Data/MapData/a.mps", b"map", true),
        ]);
        let source = MemorySource::new(&[("Sample Game.zip", &archive)]);
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 4,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let target = import_zip(&source, &temp.0, "sample-game", &options, &|_| {}).unwrap();
        assert_eq!(target, temp.0.join("sample-game.zip"));
        assert_eq!(std::fs::read(&target).unwrap(), archive);
        assert_eq!(files_below(&temp.0), vec!["sample-game.zip"]);
        let game = GameDescriptor::from_zip(&target).unwrap();
        assert_eq!(game.slug, "sample-game");
    }

    #[test]
    fn a_zip_without_a_game_is_deleted_again() {
        let temp = TempDir::new();
        let archive = crate::sideload::test_support::zip(&[(b"notes.txt", b"hi", true)]);
        let source = MemorySource::new(&[("notes.zip", &archive)]);
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = import_zip(&source, &temp.0, "notes", &options, &|_| {}).unwrap_err();
        assert!(matches!(&error, ImportError::Failed(why) if why.contains("no WOLF RPG game")));
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    #[test]
    fn a_zip_added_already_is_refused_and_a_short_disk_is_an_error() {
        let temp = TempDir::new();
        let archive =
            crate::sideload::test_support::zip(&[(b"Data/BasicData/Game.dat", &game_dat(), true)]);
        let source = MemorySource::new(&[("g.zip", &archive)]);
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        import_zip(&source, &temp.0, "g", &options, &|_| {}).unwrap();
        let again = import_zip(&source, &temp.0, "g", &options, &|_| {}).unwrap_err();
        assert_eq!(again, ImportError::AlreadyAdded("g".into()));

        let tight = ImportOptions {
            free_bytes: &|_| Some(5),
            ..options
        };
        let error = import_zip(&source, &temp.0, "h", &tight, &|_| {}).unwrap_err();
        assert!(matches!(error, ImportError::NoSpace { free: 5, .. }));
        assert_eq!(files_below(&temp.0), vec!["g.zip"]);
    }

    #[test]
    fn cancelling_a_zip_copy_deletes_the_partial_file() {
        let temp = TempDir::new();
        let archive = vec![7u8; CHUNK * 3];
        let mut source = MemorySource::new(&[("big.zip", &archive)]);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        source.on_open = Some(Box::new(move |_| flag.store(true, Ordering::Relaxed)));
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = import_zip(&source, &temp.0, "big", &options, &|_| {}).unwrap_err();
        assert_eq!(error, ImportError::Cancelled);
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }
}
