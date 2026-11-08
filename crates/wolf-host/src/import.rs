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
//! This module knows no platform: the entries come from a [`GameSource`], a picked folder's
//! provider or a `.zip` archive ([`crate::zip_source::ZipSource`]), whose needed entries are
//! inflated once into the same folder.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use wolf_parsers::extract_pe_icon;

use crate::refusal::Refusal;
use crate::sideload::{ICON_ICO, ICON_PNG, game_count, import_plan, refusal_for_paths};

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
    write_icon_sidecar(source, &staging, &plan, &entries);
    let result = copy_into(
        source,
        &staging,
        &plan.copies,
        &entries,
        total,
        options,
        progress,
    )
    .and_then(|()| std::fs::rename(&staging, &target).map_err(failed));
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result.map(|()| target)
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
            let Some((index, relative)) = in_source_order.get(at).copied() else {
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
    use crate::sideload::test_support::{ZipFile, zip_files};
    use crate::sideload::{GameDescriptor, locate_game_dir};
    use crate::zip_source::{ReadAt, ZipSource};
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

    fn run(source: &dyn GameSource, dest: &Path, slug: &str) -> Result<PathBuf, ImportError> {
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
    fn a_loose_game_ico_is_kept_as_it_is_and_not_replaced_by_the_executable_icon() {
        let author_ico = b"\x00\x00\x01\x00 the authors Game.ico".to_vec();
        // The editor's default icon is in the executable; the author's own lies beside it, in a
        // game with a `Data` folder and in one packed in a `Data.wolf`.
        let unpacked = {
            let mut files = shipped(&game_dat());
            files.retain(|(path, _)| path != "Fixture Game/Game.exe");
            files.push(("Fixture Game/Game.exe".into(), synthetic_pe(&png(90), 4, 4)));
            files.push(("Fixture Game/Game.ico".into(), author_ico.clone()));
            files
        };
        let packed = vec![
            ("Fixture Game/Data.wolf".to_owned(), b"archive".to_vec()),
            (
                "Fixture Game/Game.exe".to_owned(),
                synthetic_pe(&png(90), 4, 4),
            ),
            ("Fixture Game/Game.ico".to_owned(), author_ico.clone()),
        ];
        for files in [unpacked, packed] {
            let temp = TempDir::new();
            let target = run(&memory(&files), &temp.0, "fixture-game").unwrap();
            assert_eq!(std::fs::read(target.join(ICON_ICO)).unwrap(), author_ico);
            assert!(!target.join(ICON_PNG).exists());
            // Neither the executable nor the icon is a file of the game.
            let copied = files_below(&target);
            assert!(
                !copied.iter().any(|path| path.ends_with(".exe")),
                "{copied:?}"
            );
            assert!(!copied.contains(&"Game.ico".to_owned()), "{copied:?}");
        }
    }

    #[test]
    fn an_icon_png_still_beats_a_game_ico_in_the_sidecar() {
        let temp = TempDir::new();
        let mut files = shipped(&game_dat());
        files.push(("Fixture Game/icon.png".into(), png(200)));
        files.push(("Fixture Game/Game.ico".into(), b"\x00\x00\x01\x00".to_vec()));
        let target = run(&memory(&files), &temp.0, "fixture-game").unwrap();
        assert!(target.join(ICON_PNG).is_file());
        assert!(!target.join(ICON_ICO).exists());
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
    fn a_game_keeps_its_own_soundfont_wherever_it_lies_beside_or_in_its_data_folder() {
        let temp = TempDir::new();
        let mut files = shipped(&game_dat());
        files.push(("Fixture Game/GM.sf2".into(), b"beside".to_vec()));
        files.push(("Fixture Game/Data/Piano.sf2".into(), b"inside".to_vec()));
        files.push((
            "Fixture Game/Extras/Other.sf2".into(),
            b"elsewhere".to_vec(),
        ));
        let target = run(&memory(&files), &temp.0, "fixture-game").unwrap();
        let below = files_below(&target);
        assert!(below.contains(&"GM.sf2".to_owned()), "{below:?}");
        assert!(below.contains(&"Data/Piano.sf2".to_owned()), "{below:?}");
        assert!(
            !below.iter().any(|path| path.contains("Other.sf2")),
            "{below:?}"
        );
        assert_eq!(std::fs::read(target.join("GM.sf2")).unwrap(), b"beside");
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

    // ---- a game inside a zip archive ----

    /// `files` as an archive, deflated and stored entries alternating.
    fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        let entries: Vec<ZipFile> = files
            .iter()
            .enumerate()
            .map(|(i, (path, bytes))| ZipFile::new(path.as_bytes(), bytes, i % 2 == 0))
            .collect();
        zip_files(&entries)
    }

    fn zip_source(archive: Vec<u8>) -> Result<ZipSource<Vec<u8>>, String> {
        let len = archive.len() as u64;
        ZipSource::new(Arc::new(archive), len)
    }

    fn run_zip(archive: Vec<u8>, dest: &Path, slug: &str) -> Result<PathBuf, ImportError> {
        run(
            &zip_source(archive).map_err(ImportError::Failed)?,
            dest,
            slug,
        )
    }

    /// What `dir` holds as `(path, bytes)`.
    fn contents(dir: &Path) -> Vec<(String, Vec<u8>)> {
        files_below(dir)
            .into_iter()
            .map(|path| {
                let bytes = std::fs::read(dir.join(&path)).unwrap();
                (path, bytes)
            })
            .collect()
    }

    /// Bytes that deflate to something smaller but not to nothing.
    fn patterned(len: usize) -> Vec<u8> {
        let mut state = 12345u32;
        (0..len)
            .map(|i| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
                if i % 3 == 0 {
                    u8::try_from(state >> 24).unwrap()
                } else {
                    u8::try_from(i % 7).unwrap()
                }
            })
            .collect()
    }

    #[test]
    fn a_zip_imports_to_the_files_of_the_same_loose_layout() {
        let temp = TempDir::new();
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("Data/BasicData/Game.dat".into(), game_dat()),
            ("Data/MapData/a.mps".into(), b"map".to_vec()),
            ("Data/Pictures/deep/er/p.png".into(), b"pic".to_vec()),
            ("Game.exe".into(), b"MZ".to_vec()),
            ("readme.txt".into(), b"read me".to_vec()),
            ("Font.ttf".into(), b"font".to_vec()),
            ("Editor/Editor.exe".into(), b"MZ".to_vec()),
        ];
        files.sort();
        let from_folder = run(&memory(&files), &temp.0.join("folder"), "g").unwrap();
        let from_zip = run_zip(zip_of(&files), &temp.0.join("zip"), "g").unwrap();
        assert_eq!(contents(&from_zip), contents(&from_folder));
        assert_eq!(
            files_below(&from_zip),
            vec![
                "Data/BasicData/Game.dat",
                "Data/MapData/a.mps",
                "Data/Pictures/deep/er/p.png",
                "Font.ttf",
            ]
        );
    }

    #[test]
    fn the_files_are_opened_in_the_order_of_the_source_not_of_their_names() {
        // A solid archive is read forward: a file listed late and named early must not make the
        // import go back to the start of the stream for it.
        let temp = TempDir::new();
        let files = [
            ("Data/BasicData/Game.dat", game_dat()),
            ("Data/Z/last-in-the-name.bin", b"1".to_vec()),
            ("Data/M/middle.bin", b"2".to_vec()),
            ("Data/A/first-in-the-name.bin", b"3".to_vec()),
        ]
        .map(|(path, bytes)| (path.to_owned(), bytes));
        let source = memory(&files);
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        import_game(&source, &temp.0.join("g"), "g", &options, &|_| {}).unwrap();
        let opened = source.opened();
        let wanted: Vec<String> = files.iter().map(|(path, _)| path.clone()).collect();
        assert_eq!(opened, wanted);
    }

    #[test]
    #[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
    fn a_7z_or_rar_imports_to_the_files_of_the_same_loose_layout() {
        use crate::archive_fixtures::{rar, sevenz};
        use crate::rar_source::RarSource;
        use crate::sevenz_source::SevenZSource;
        let temp = TempDir::new();
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("Data/BasicData/Game.dat".into(), game_dat()),
            ("Data/MapData/a.mps".into(), b"map".to_vec()),
            ("Data/MapData/big.mps".into(), patterned(150_000)),
            ("Data/Pictures/deep/er/p.png".into(), b"pic".to_vec()),
            ("Game.exe".into(), b"MZ".to_vec()),
            ("readme.txt".into(), b"read me".to_vec()),
            ("Font.ttf".into(), b"font".to_vec()),
            ("Editor/Editor.exe".into(), b"MZ".to_vec()),
        ];
        files.sort();
        let from_folder = run(&memory(&files), &temp.0.join("folder"), "g").unwrap();
        let archives: Vec<(&str, Box<dyn GameSource>)> = {
            let boxed = |bytes: Vec<u8>, seven: bool| -> Box<dyn GameSource> {
                let len = bytes.len() as u64;
                if seven {
                    Box::new(SevenZSource::new(Arc::new(bytes), len).unwrap())
                } else {
                    Box::new(RarSource::new(Arc::new(bytes), len).unwrap())
                }
            };
            let v5 = rars::ArchiveVersion::Rar50;
            vec![
                ("7z solid", boxed(sevenz(&files, true), true)),
                ("7z", boxed(sevenz(&files, false), true)),
                ("rar5 solid", boxed(rar(&files, v5, true), false)),
                ("rar5", boxed(rar(&files, v5, false), false)),
                (
                    "rar4 solid",
                    boxed(rar(&files, rars::ArchiveVersion::Rar29, true), false),
                ),
            ]
        };
        for (kind, source) in archives {
            for workers in [1, 4] {
                let dest = temp.0.join(format!("{}-{workers}", kind.replace(' ', "-")));
                let cancel = AtomicBool::new(false);
                let options = ImportOptions {
                    workers,
                    cancel: &cancel,
                    free_bytes: ROOMY,
                };
                let imported = import_game(source.as_ref(), &dest, "g", &options, &|_| {})
                    .unwrap_or_else(|error| panic!("{kind}, {workers} workers: {error}"));
                assert_eq!(
                    contents(&imported),
                    contents(&from_folder),
                    "{kind}, {workers}"
                );
            }
        }
    }

    #[test]
    fn a_game_under_one_top_folder_of_the_zip_imports_the_same() {
        let temp = TempDir::new();
        let files = shipped(&game_dat());
        let from_folder = run(&memory(&files), &temp.0.join("folder"), "g").unwrap();
        let from_zip = run_zip(zip_of(&files), &temp.0.join("zip"), "g").unwrap();
        assert_eq!(contents(&from_zip), contents(&from_folder));
        assert_eq!(files_below(&from_zip).len(), 4);
    }

    #[test]
    fn the_imported_zip_describes_the_game_the_archive_does() {
        let temp = TempDir::new();
        let mut files = shipped(&game_dat());
        files.push(("Fixture Game/icon.png".into(), png(200)));
        let archive = temp.0.join("Fixture Game.zip");
        std::fs::write(&archive, zip_of(&files)).unwrap();
        let original = GameDescriptor::from_zip(&archive).unwrap();
        let source = ZipSource::from_file(std::fs::File::open(&archive).unwrap()).unwrap();
        let target = run(&source, &temp.0.join("library"), &original.slug).unwrap();
        let imported = GameDescriptor::from_dir(&target).unwrap();
        assert_eq!(imported.title, original.title);
        assert_eq!(imported.slug, original.slug);
        assert_eq!(imported.icon, original.icon);
        assert!(imported.icon.is_some());
        assert!(!imported.is_archive);
    }

    #[test]
    fn a_data_wolf_in_a_zip_is_copied_as_shipped_into_its_own_folder() {
        let temp = TempDir::new();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("Pick/Data.wolf".into(), patterned(5000)),
            ("Pick/Data2.wolf".into(), b"more".to_vec()),
            ("Pick/Game.exe".into(), b"MZ".to_vec()),
            ("Pick/readme.txt".into(), b"x".to_vec()),
        ];
        let target = run_zip(zip_of(&files), &temp.0, "pick").unwrap();
        assert_eq!(target, temp.0.join("pick"));
        assert_eq!(files_below(&target), vec!["Data.wolf", "Data2.wolf"]);
        assert_eq!(std::fs::read(target.join("Data.wolf")).unwrap(), files[0].1);
        assert!(locate_game_dir(&target).is_some());
        assert_eq!(
            files_below(&temp.0).len(),
            2,
            "only the folder is in the library"
        );
    }

    #[test]
    fn stored_deflated_and_chunk_spanning_entries_round_trip() {
        let temp = TempDir::new();
        let big = patterned(CHUNK * 3 + 17);
        let files: Vec<(String, Vec<u8>)> = vec![
            ("Data/BasicData/Game.dat".into(), game_dat()),
            ("Data/Big/stored.bin".into(), big.clone()),
            ("Data/Big/deflated.bin".into(), big.clone()),
            ("Data/Big/empty.bin".into(), Vec::new()),
            ("Data/Big/one.bin".into(), vec![9]),
        ];
        let entries: Vec<ZipFile> = files
            .iter()
            .map(|(path, bytes)| ZipFile::new(path.as_bytes(), bytes, path.contains("deflated")))
            .collect();
        let archive = zip_files(&entries);
        assert!(
            archive.len() < big.len() * 2,
            "the deflated copy must be smaller than the stored one"
        );
        let target = run_zip(archive, &temp.0, "big").unwrap();
        for (path, bytes) in &files {
            assert_eq!(&std::fs::read(target.join(path)).unwrap(), bytes, "{path}");
        }
    }

    #[test]
    fn a_damaged_archive_fails_cleanly_and_leaves_no_staging_folder() {
        let temp = TempDir::new();
        let files = vec![
            ("Data/BasicData/Game.dat".to_owned(), game_dat()),
            ("Data/MapData/a.mps".to_owned(), patterned(4000)),
        ];
        let archive = zip_of(&files);

        // The tail is gone: no end record.
        let cut = archive[..archive.len() - 10].to_vec();
        assert!(matches!(
            run_zip(cut, &temp.0, "g"),
            Err(ImportError::Failed(_))
        ));

        // A checksum that is not the content's.
        let entries = [
            ZipFile::new(b"Data/BasicData/Game.dat", &files[0].1, true),
            ZipFile::new(b"Data/MapData/a.mps", &files[1].1, true).with_crc(0xdead_beef),
        ];
        let error = run_zip(zip_files(&entries), &temp.0, "g").unwrap_err();
        assert!(
            matches!(&error, ImportError::Failed(why) if why.contains("a.mps") && why.contains("checksum")),
            "{error}"
        );
        let entries = [
            ZipFile::new(b"Data/BasicData/Game.dat", &files[0].1, false),
            ZipFile::new(b"Data/MapData/a.mps", &files[1].1, false).with_crc(1),
        ];
        assert!(matches!(
            run_zip(zip_files(&entries), &temp.0, "g"),
            Err(ImportError::Failed(why)) if why.contains("checksum")
        ));

        // The directory is whole but the data of an entry is not there.
        let big = patterned(CHUNK * 2);
        for deflated in [false, true] {
            let entries = [
                ZipFile::new(b"Data/BasicData/Game.dat", &files[0].1, true),
                ZipFile::new(b"Data/MapData/big.bin", &big, deflated),
            ];
            let archive = zip_files(&entries);
            let big_entry = crate::sideload::read_zip_directory(&archive).unwrap()[1].offset();
            let hole =
                usize::try_from(big_entry).unwrap() + 30 + b"Data/MapData/big.bin".len() + 1000;
            let end = archive.len() - 22;
            let directory_start =
                u32::from_le_bytes(archive[end + 16..end + 20].try_into().unwrap()) as usize;
            let file = Arc::new(Holed {
                bytes: archive.clone(),
                from: hole,
                to: directory_start,
                lost: AtomicBool::new(false),
            });
            let source = ZipSource::new(file.clone(), archive.len() as u64).unwrap();
            // The stretch goes missing after the archive was listed.
            file.lost.store(true, Ordering::Relaxed);
            let error = run(&source, &temp.0, "g").unwrap_err();
            assert!(
                matches!(&error, ImportError::Failed(why) if why.contains("big.bin") && why.contains("cut short")),
                "deflated {deflated}: {error}"
            );
        }
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
        assert!(!temp.0.join(".importing-g").exists());
    }

    /// A file with a stretch that reads as nothing once `lost` is set.
    struct Holed {
        bytes: Vec<u8>,
        from: usize,
        to: usize,
        lost: AtomicBool,
    }

    impl ReadAt for Holed {
        fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
            let offset = usize::try_from(offset).unwrap();
            let lost = self.lost.load(Ordering::Relaxed);
            if lost && (self.from..self.to).contains(&offset) {
                return Ok(0);
            }
            let end = if lost && offset < self.from {
                self.from
            } else {
                self.bytes.len()
            };
            let Some(rest) = self.bytes.get(offset..end) else {
                return Ok(0);
            };
            let n = rest.len().min(buf.len());
            buf[..n].copy_from_slice(&rest[..n]);
            Ok(n)
        }
    }

    #[test]
    fn cancelling_a_zip_import_deletes_the_staging_folder() {
        let temp = TempDir::new();
        let files = vec![
            ("Data/BasicData/Game.dat".to_owned(), game_dat()),
            ("Data/MapData/big.bin".to_owned(), patterned(CHUNK * 4)),
        ];
        let source = zip_source(zip_of(&files)).unwrap();
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        let error = import_game(&source, &temp.0, "g", &options, &|progress| {
            if progress.bytes_done > 0 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .unwrap_err();
        assert_eq!(error, ImportError::Cancelled);
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
        assert!(!temp.0.join(".importing-g").exists());
    }

    #[test]
    fn a_zip_is_judged_like_a_folder() {
        let temp = TempDir::new();
        let dat = game_dat();
        let two: Vec<(String, Vec<u8>)> = vec![
            ("Games/One/Data/BasicData/Game.dat".into(), dat.clone()),
            ("Games/One/Game.exe".into(), b"MZ".to_vec()),
            ("Games/Two/Data/BasicData/Game.dat".into(), dat),
            ("Games/Two/Game.exe".into(), b"MZ".to_vec()),
        ];
        assert_eq!(
            run_zip(zip_of(&two), &temp.0, "g").unwrap_err(),
            ImportError::ManyGames
        );
        let none: Vec<(String, Vec<u8>)> = vec![
            ("Docs/readme.txt".into(), b"x".to_vec()),
            ("Docs/".into(), Vec::new()),
        ];
        assert_eq!(
            run_zip(zip_of(&none), &temp.0, "g").unwrap_err(),
            ImportError::NoGame
        );
        let pro: Vec<(String, Vec<u8>)> = vec![
            ("Pro Game/GamePro.exe".into(), b"MZ".to_vec()),
            ("Pro Game/Data.bin".into(), b"locked".to_vec()),
        ];
        let error = run_zip(zip_of(&pro), &temp.0, "g").unwrap_err();
        let folder = run(&memory(&pro), &temp.0, "g").unwrap_err();
        assert_eq!(error, ImportError::Refused(Refusal::Protected));
        assert_eq!(error, folder);
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    #[test]
    fn a_shift_jis_name_without_the_utf8_flag_is_read_as_shift_jis() {
        let temp = TempDir::new();
        // 表 ends in the byte of a backslash; the name must be decoded before it is split.
        let (name, _, _) = encoding_rs::SHIFT_JIS.encode("Data/Pictures/表示.png");
        assert!(name.contains(&b'\\'));
        let dat = game_dat();
        let archive = zip_files(&[
            ZipFile::new(b"Data/BasicData/Game.dat", &dat, true),
            ZipFile::new(&name, b"picture", true),
        ]);
        let target = run_zip(archive, &temp.0, "g").unwrap();
        assert_eq!(
            files_below(&target),
            vec!["Data/BasicData/Game.dat", "Data/Pictures/表示.png"]
        );
        assert_eq!(
            std::fs::read(target.join("Data/Pictures/表示.png")).unwrap(),
            b"picture"
        );
    }

    #[test]
    fn four_workers_open_the_same_archive_file_at_once() {
        let temp = TempDir::new();
        let mut files: Vec<(String, Vec<u8>)> =
            vec![("Data/BasicData/Game.dat".into(), game_dat())];
        files.extend((0..300).map(|i| {
            (
                format!("Data/Pictures/d{}/f{i}.bin", i % 7),
                patterned(100 + i * 13),
            )
        }));
        let archive = temp.0.join("many.zip");
        std::fs::write(&archive, zip_of(&files)).unwrap();
        let source = ZipSource::from_file(std::fs::File::open(&archive).unwrap()).unwrap();
        let target = run(&source, &temp.0.join("library"), "many").unwrap();
        for (path, bytes) in &files {
            assert_eq!(&std::fs::read(target.join(path)).unwrap(), bytes, "{path}");
        }
        assert_eq!(files_below(&target).len(), files.len());
    }

    #[test]
    fn free_space_and_progress_count_the_inflated_sizes() {
        let temp = TempDir::new();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("Data/BasicData/Game.dat".into(), game_dat()),
            ("Data/MapData/a.bin".into(), vec![0; 100_000]),
            ("Game.exe".into(), vec![0; 50_000]),
        ];
        let entries: Vec<ZipFile> = files
            .iter()
            .map(|(path, bytes)| ZipFile::new(path.as_bytes(), bytes, true))
            .collect();
        let archive = zip_files(&entries);
        let wanted = (files[0].1.len() + files[1].1.len()) as u64;
        assert!(
            (archive.len() as u64) < wanted,
            "the archive is smaller than its content"
        );

        let source = zip_source(archive).unwrap();
        let cancel = AtomicBool::new(false);
        let tight = ImportOptions {
            workers: 2,
            cancel: &cancel,
            free_bytes: &|_| Some(wanted - 1),
        };
        let error = import_game(&source, &temp.0, "g", &tight, &|_| {}).unwrap_err();
        assert_eq!(
            error,
            ImportError::NoSpace {
                needed: wanted,
                free: wanted - 1
            }
        );

        let last = Mutex::new(Progress::default());
        let exact = ImportOptions {
            free_bytes: &|_| Some(wanted),
            ..tight
        };
        import_game(&source, &temp.0, "g", &exact, &|p| {
            *last.lock().unwrap() = p;
        })
        .unwrap();
        assert_eq!(
            *last.lock().unwrap(),
            Progress {
                files_done: 2,
                files_total: 2,
                bytes_done: wanted,
                bytes_total: wanted,
            }
        );
    }

    #[test]
    fn an_entry_the_game_does_not_need_never_blocks_the_import() {
        let temp = TempDir::new();
        let dat = game_dat();
        let archive = zip_files(&[
            ZipFile::new(b"Data/BasicData/Game.dat", &dat, true),
            ZipFile::new(b"readme.txt", b"locked", false).encrypted(),
            ZipFile::new(b"Editor/tool.bin", b"packed", false).with_method(12),
        ]);
        let target = run_zip(archive, &temp.0, "g").unwrap();
        assert_eq!(files_below(&target), vec!["Data/BasicData/Game.dat"]);

        // The same entries are an error when the game needs them.
        for (entry, why) in [
            (
                ZipFile::new(b"Data/MapData/a.mps", b"x", false).encrypted(),
                "encrypted",
            ),
            (
                ZipFile::new(b"Data/MapData/a.mps", b"x", false).with_method(12),
                "compression method",
            ),
        ] {
            let archive = zip_files(&[ZipFile::new(b"Data/BasicData/Game.dat", &dat, true), entry]);
            let error = run_zip(archive, &temp.0, "h").unwrap_err();
            assert!(
                matches!(&error, ImportError::Failed(text) if text.contains("a.mps") && text.contains(why)),
                "{error}"
            );
        }
        assert_eq!(files_below(&temp.0), vec!["g/Data/BasicData/Game.dat"]);
    }

    #[test]
    fn hostile_names_never_reach_outside_the_staging_folder() {
        let temp = TempDir::new();
        let library = temp.0.join("library");
        let dat = game_dat();
        let hostile: [&[u8]; 12] = [
            b"../escape.txt",
            b"../Data/escape.mps",
            b"Data/../../escape.mps",
            b"Data/MapData/../../../escape.mps",
            b"/abs/Data/escape.mps",
            br"\abs\Data\escape.mps",
            b"C:/Data/escape.mps",
            br"C:\Data\escape.mps",
            b"Data//empty.mps",
            b"Data/./dot.mps",
            br"..\..\Font.ttf",
            b"Data/MapData/colon:stream.mps",
        ];
        let mut entries = vec![ZipFile::new(b"Data/BasicData/Game.dat", &dat, true)];
        entries.extend(
            hostile
                .iter()
                .map(|name| ZipFile::new(name, b"evil", false)),
        );
        let target = run_zip(zip_files(&entries), &library, "g").unwrap();
        // Nothing but the folder of the game was made, and it holds the one safe file and the
        // leading-slash entries cut to relative names inside it.
        assert_eq!(
            files_below(&temp.0)
                .iter()
                .filter(|p| !p.starts_with("library/g/"))
                .count(),
            0
        );
        let inside = files_below(&target);
        assert!(
            inside.contains(&"Data/BasicData/Game.dat".to_owned()),
            "{inside:?}"
        );
        assert!(
            inside.iter().all(|path| !path.contains("escape")
                || path.starts_with("Data/abs/")
                || path.starts_with("abs/")),
            "{inside:?}"
        );
        // Names with an empty or `.` component, or a `:`, are left out, not repaired.
        for odd in ["empty.mps", "dot.mps", "colon"] {
            assert!(
                !inside.iter().any(|path| path.contains(odd)),
                "{odd}: {inside:?}"
            );
        }
        for path in ["escape.txt", "Font.ttf"] {
            assert!(!temp.0.join(path).exists() && !library.join(path).exists());
        }
        assert!(!temp.0.join("Data").exists() && !library.join("Data").exists());
    }

    #[test]
    fn the_copy_itself_refuses_a_name_outside_its_folder() {
        let temp = TempDir::new();
        let source = MemorySource::new(&[("a", b"evil")]);
        let entries = source.list().unwrap();
        let cancel = AtomicBool::new(false);
        let options = ImportOptions {
            workers: 1,
            cancel: &cancel,
            free_bytes: ROOMY,
        };
        for relative in ["../escape", "/escape", "Data/../../escape"] {
            let plan = crate::sideload::ImportPlan {
                copies: vec![(0, relative.to_owned())],
                icons: Vec::new(),
            };
            let staging = temp.0.join("staging");
            std::fs::create_dir_all(&staging).unwrap();
            let error = copy_into(
                &source,
                &staging,
                &plan.copies,
                &entries,
                Progress::default(),
                &options,
                &|_| {},
            )
            .unwrap_err();
            assert!(matches!(error, ImportError::Failed(_)), "{relative}");
        }
        assert_eq!(files_below(&temp.0), Vec::<String>::new());
    }

    // ---- a game that bundles other games ----

    const PACKAGE: &str = "wolf_game_v224z_en";

    /// The game `PACKAGE/`, alone: its own `Game.dat` is the readable one.
    fn package_game(dat: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<(String, Vec<u8>)> = [
            ("Game.exe", b"MZ".as_slice()),
            ("Data/BasicData/Game.dat", dat),
            ("Data/MapData/a.mps", b"map"),
            ("Data/AutoBackup1/BasicData/Game.dat", dat),
            ("Font.ttf", b"font"),
        ]
        .into_iter()
        .map(|(path, bytes)| (format!("{PACKAGE}/{path}"), bytes.to_vec()))
        .collect();
        files.sort();
        files
    }

    /// The editor package: the game plus a sample game in `Extras/` and blank
    /// templates (`Data` folders only) in `Other Data Collection/`. The bundled
    /// `Game.dat` files are not valid, so a title read from one would show.
    fn bundling_package(dat: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut files = package_game(dat);
        for path in [
            "Extras/SaveMapEvPos(Dev)/Game.exe",
            "Extras/SaveMapEvPos(Dev)/Data/BasicData/Game.dat",
            "Extras/SaveMapEvPos(Dev)/Data/MapData/b.mps",
            "Extras/SaveMapEvPos(Dev)/Data/AutoBackup1/BasicData/Game.dat",
            "Extras/SaveMapEvPos(Dev)/icon.png",
            "Other Data Collection/(Blank Data [With Base System])/Data/BasicData/Game.dat",
            "Other Data Collection/(Completely Blank Data)/Data/BasicData/Game.dat",
            "Other Data Collection/(Completely Blank Data)/Data/AutoBackup1/BasicData/Game.dat",
        ] {
            files.push((format!("{PACKAGE}/{path}"), b"bundled".to_vec()));
        }
        files.sort();
        files
    }

    fn write_tree(dir: &Path, files: &[(String, Vec<u8>)]) {
        for (path, bytes) in files {
            let at = dir.join(path);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, bytes).unwrap();
        }
    }

    #[test]
    fn a_game_bundling_other_games_imports_as_the_game_alone() {
        let temp = TempDir::new();
        let alone = run(
            &memory(&package_game(&game_dat())),
            &temp.0.join("alone"),
            "g",
        )
        .unwrap();
        let bundled = run(
            &memory(&bundling_package(&game_dat())),
            &temp.0.join("bundled"),
            "g",
        )
        .unwrap();
        assert_eq!(contents(&bundled), contents(&alone));
        assert_eq!(
            files_below(&bundled),
            vec![
                "Data/AutoBackup1/BasicData/Game.dat",
                "Data/BasicData/Game.dat",
                "Data/MapData/a.mps",
                "Font.ttf",
            ]
        );
    }

    #[test]
    fn the_bundled_games_are_never_opened() {
        let temp = TempDir::new();
        let source = memory(&bundling_package(&game_dat()));
        run(&source, &temp.0, "g").unwrap();
        let opened = source.opened();
        assert!(
            !opened
                .iter()
                .any(|path| path.contains("Extras") || path.contains("Other Data Collection")),
            "{opened:?}"
        );
    }

    #[test]
    fn a_zip_of_a_game_bundling_other_games_imports_as_the_game_alone() {
        let temp = TempDir::new();
        let alone = run_zip(
            zip_of(&package_game(&game_dat())),
            &temp.0.join("alone"),
            "g",
        )
        .unwrap();
        let bundled = run_zip(
            zip_of(&bundling_package(&game_dat())),
            &temp.0.join("bundled"),
            "g",
        )
        .unwrap();
        assert_eq!(contents(&bundled), contents(&alone));
        assert_eq!(files_below(&bundled).len(), 4);
    }

    #[test]
    fn a_bundling_game_beside_an_unrelated_game_is_still_refused() {
        let temp = TempDir::new();
        let mut files = bundling_package(&game_dat());
        files.push(("elsewhere/Game.exe".into(), b"MZ".to_vec()));
        files.push(("elsewhere/Data/BasicData/Game.dat".into(), game_dat()));
        let error = run(&memory(&files), &temp.0, "g").unwrap_err();
        assert_eq!(error, ImportError::ManyGames);
    }

    #[test]
    fn a_folder_named_like_the_start_of_another_is_a_second_game() {
        let temp = TempDir::new();
        let dat = game_dat();
        let source = MemorySource::new(&[
            ("game/Game.exe", b"MZ"),
            ("game/Data/BasicData/Game.dat", &dat),
            ("game2/Game.exe", b"MZ"),
            ("game2/Data/BasicData/Game.dat", &dat),
        ]);
        let error = run(&source, &temp.0, "g").unwrap_err();
        assert_eq!(error, ImportError::ManyGames);
    }

    #[test]
    fn the_library_finds_the_outer_game_of_a_bundling_folder_and_zip() {
        let temp = TempDir::new();
        let files = bundling_package(&game_dat());
        let folder = temp.0.join("picked");
        write_tree(&folder, &files);

        // A folder: the picked one, and the package inside it.
        for root in [folder.clone(), folder.join(PACKAGE)] {
            let located = locate_game_dir(&root).unwrap();
            assert_eq!(located.data_dir, folder.join(PACKAGE).join("Data"));
            assert_eq!(
                located.game_dirs,
                vec![folder.join(PACKAGE), folder.join(PACKAGE).join("Data")]
            );
            let described = GameDescriptor::from_dir(&root).unwrap();
            // The title is the outer game's (the bundled `Game.dat` files read as no title).
            assert_eq!(described.title, "New Game");
        }

        // The archive of it.
        let archive = temp.0.join("package.zip");
        std::fs::write(&archive, zip_of(&files)).unwrap();
        let described = GameDescriptor::from_zip(&archive).unwrap();
        assert_eq!(described.title, "New Game");
    }

    #[test]
    fn the_library_describes_a_folder_and_its_import_alike() {
        let temp = TempDir::new();
        let files = bundling_package(&game_dat());
        let folder = temp.0.join("picked");
        write_tree(&folder, &files);
        let original = GameDescriptor::from_dir(&folder).unwrap();
        let target = run(&memory(&files), &temp.0.join("library"), &original.slug).unwrap();
        let imported = GameDescriptor::from_dir(&target).unwrap();
        assert_eq!(imported.title, original.title);
        assert_eq!(imported.icon, original.icon);
        // The sample game's `icon.png` is not the game's.
        assert_eq!(original.icon, None);
    }
}
