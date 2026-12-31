//! A game inside a `.zip` file, served from the file: [`ZipFiles`] keeps the archive's central
//! directory and reads and inflates an entry when the game asks for it.
//!
//! Opening a game with [`crate::sideload::open_zip_file`] reads the whole archive and keeps every
//! file of the `Data` folder inflated in a [`MemoryFiles`](crate::MemoryFiles) for as long as the
//! game plays: the resident size is the game's unpacked size, and the archive's own bytes come on
//! top while it opens. [`open_zip_game`] keeps nothing but the directory (a few dozen bytes an
//! entry) and the open file; the listing, the names a game finds and the `.wolf` archives mounted
//! below the files are as the eager reader's, and an entry costs its own size while it is read.
//!
//! The archive is read by position ([`ReadAt`]): reads need no seek offset shared with others.
//! There is no per-file cache: a file read twice is inflated twice, as a file of a folder is read
//! from the disk twice. An entry that cannot be unpacked at all (encrypted, or packed by another
//! method than stored or deflate) is refused when the game is opened, as it is by the eager
//! reader; one that is damaged inside reads as absent.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use wolf_parsers::ByteSource;
use wolf_parsers::pe_version::EXE_VERSION_RECORD;

use crate::containers::{ArchiveNames, ContainerRegistry};
use crate::files::{
    CaseIndex, GameFiles, data_path, layer_archives, list_table, open_memory_files_with,
};
use crate::refusal::is_wrapped_non_font;
use crate::sideload::{
    ArchiveKind, SideloadError, Sideloaded, ZipEntry, check_entry, ingest_with,
    load_archive_reading, normalize_path, read_zip_directory_from, read_zip_entry_from,
};
use crate::zip_source::{Cursor, ReadAt};

/// The files below a game's data root, read from a ZIP archive when asked for.
#[derive(Clone)]
pub struct ZipFiles {
    source: Arc<dyn ReadAt>,
    len: u64,
    entries: BTreeMap<String, ZipEntry>,
    /// The first of `entries` by sorted path for each lower-cased path.
    lower: Arc<CaseIndex>,
    /// [`EXE_VERSION_RECORD`] of the executable in the archive, served when no entry is it.
    record: Option<Vec<u8>>,
    /// The game's executables beside the data root, by the name they are looked up by; read
    /// when asked for ([`GameFiles::open_executable`]).
    executables: Vec<(&'static str, ZipEntry)>,
}

impl fmt::Debug for ZipFiles {
    /// The file names only: the archive runs to hundreds of megabytes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.entries.keys()).finish()
    }
}

impl ZipFiles {
    /// The paths of the files, relative to the data root.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// Returns the number of files in the archive.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the archive holds no file.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl GameFiles for ZipFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let Some(entry) = self
            .lower
            .canonical(&self.entries, path)
            .and_then(|key| self.entries.get(key))
        else {
            let asks_record = data_path(path).eq_ignore_ascii_case(EXE_VERSION_RECORD);
            return self.record.clone().filter(|_| asks_record);
        };
        let mut cursor = Cursor::new(Arc::clone(&self.source), self.len);
        read_zip_entry_from(&mut cursor, entry).ok()
    }

    /// Files directly inside `dir`, and the first level of its folders.
    fn list(&self, dir: &str) -> Vec<String> {
        list_table(&self.entries, dir)
    }

    fn open_executable(&self, name: &str) -> Option<Arc<dyn ByteSource>> {
        let (_, entry) = self
            .executables
            .iter()
            .find(|(found, _)| found.eq_ignore_ascii_case(name))?;
        let mut cursor = Cursor::new(Arc::clone(&self.source), self.len);
        let bytes = read_zip_entry_from(&mut cursor, entry).ok()?;
        Some(Arc::new(bytes))
    }

    /// Told from the names at hand: listing a zip of many files folder by folder and file by
    /// file takes minutes.
    fn has_protected_name(&self) -> Option<bool> {
        Some(
            self.entries
                .keys()
                .any(|path| path.split('/').any(is_wrapped_non_font)),
        )
    }
}

/// A game opened from a ZIP file.
pub struct ZipGame {
    /// The files below the data root, with each `.wolf` archive among them that `registry` claims
    /// mounted below the loose files.
    pub files: Arc<dyn GameFiles>,
    /// The font files beside the game's `Data` folder.
    pub fonts: Vec<Vec<u8>>,
    /// The game's icon: an `icon.png`, else the one inside `Game.exe` as an `.ico` stream.
    pub icon: Option<Vec<u8>>,
}

/// The game in the ZIP file at `path`, served from the file ([`ZipFiles`]); `registry` decides
/// which archives inside the game are mounted.
///
/// # Errors
///
/// The file cannot be opened or read, is not a game archive, or holds an entry of the game that
/// cannot be unpacked at all ([`crate::sideload::open_zip_file`] fails on the same).
pub fn open_zip_game(path: &Path, registry: &ContainerRegistry) -> Result<ZipGame, SideloadError> {
    let (zip, fonts, icon) = open_zip_files(path, ArchiveNames::of(registry))?;
    Ok(ZipGame {
        files: layer_zip(zip, registry),
        fonts,
        icon,
    })
}

/// The directory of the ZIP file at `path` and the fonts it holds, without mounting the `.wolf`
/// archives inside it: what [`open_zip_game`] reads from the file. It needs no
/// [`ContainerRegistry`], so it can be made on a worker thread and finished with [`layer_zip`]
/// on the thread that plays.
///
/// # Errors
///
/// As [`open_zip_game`].
pub fn open_zip_parts(
    path: &Path,
    names: ArchiveNames<'_>,
) -> Result<(ZipFiles, Vec<Vec<u8>>), SideloadError> {
    let (zip, fonts, _icon) = open_zip_files(path, names)?;
    Ok((zip, fonts))
}

/// The files of `zip` with each `.wolf` archive among them that `registry` claims mounted below
/// the loose files.
pub fn layer_zip(zip: ZipFiles, registry: &ContainerRegistry) -> Arc<dyn GameFiles> {
    let archives: Vec<String> = zip
        .paths()
        .filter(|path| registry.is_container_name(path))
        .map(str::to_owned)
        .collect();
    let zip: Arc<dyn GameFiles> = Arc::new(zip);
    if archives.is_empty() {
        zip
    } else {
        layer_archives(zip, &archives, registry)
    }
}

/// The game in the `.zip`, `.7z` or `.rar` file at `path`, whichever it is by its signature (else
/// by its extension).
///
/// A ZIP is served from the file ([`open_zip_game`]). A 7z or RAR archive packs its files in solid
/// streams, which cannot be read file by file at play time: the game is decoded once and kept in
/// memory, so its resident size is the game's unpacked size.
///
/// # Errors
///
/// The file cannot be opened or read, is not a game archive, or holds an entry of the game that
/// cannot be unpacked.
pub fn open_archive_game(
    path: &Path,
    registry: &ContainerRegistry,
) -> Result<ZipGame, SideloadError> {
    use std::io::Read;
    let failed = |error: std::io::Error| SideloadError::new(format!("{}: {error}", path.display()));
    let mut head = [0; 8];
    let read = File::open(path)
        .and_then(|mut file| file.read(&mut head))
        .map_err(failed)?;
    let kind = ArchiveKind::from_magic(&head[..read])
        .or_else(|| ArchiveKind::from_name(&path.to_string_lossy()));
    match kind {
        Some(ArchiveKind::SevenZ | ArchiveKind::Rar) => {
            let bytes = std::fs::read(path).map_err(failed)?;
            let Sideloaded { files, fonts, icon } =
                load_archive_reading(&bytes, ArchiveNames::of(registry))?;
            Ok(ZipGame {
                files: open_memory_files_with(files, registry),
                fonts,
                icon,
            })
        }
        Some(ArchiveKind::Zip) | None => open_zip_game(path, registry),
    }
}

/// The files of a ZIP game, its fonts and its icon.
type Opened = (ZipFiles, Vec<Vec<u8>>, Option<Vec<u8>>);

/// [`ZipFiles`] of the ZIP file at `path`, with the fonts and icon read from it.
fn open_zip_files(path: &Path, names: ArchiveNames<'_>) -> Result<Opened, SideloadError> {
    let failed = |error: std::io::Error| SideloadError::new(format!("{}: {error}", path.display()));
    let file = File::open(path).map_err(failed)?;
    let len = file.metadata().map_err(failed)?.len();
    let source: Arc<dyn ReadAt> = Arc::new(file);
    let entries = read_zip_directory_from(&mut Cursor::new(Arc::clone(&source), len))?;
    let read =
        |entry: &ZipEntry| read_zip_entry_from(&mut Cursor::new(Arc::clone(&source), len), entry);
    let mut kept: BTreeMap<String, ZipEntry> = BTreeMap::new();
    let rest = ingest_with(
        entries.iter().map(|entry| (entry.name.clone(), entry)),
        read,
        names,
        |relative, entry, want, read| {
            check_entry(entry)?;
            // Same key as `MemoryFiles::insert`: later entries replace earlier ones.
            let relative = data_path(relative);
            let relative = relative.trim_start_matches("./").trim_start_matches('/');
            kept.insert(relative.to_owned(), entry.clone());
            want.then(|| read(entry)).transpose()
        },
    )?;
    let lower = Arc::new(CaseIndex::from_keys(kept.keys().map(String::as_str)));
    // Only where they are is kept: an executable is read again when it is asked for.
    let executables = rest
        .executables
        .iter()
        .filter_map(|found| {
            let entry = entries.iter().find(|entry| {
                normalize_path(&entry.name).as_deref() == Some(found.path.as_str())
            })?;
            Some((found.name, entry.clone()))
        })
        .collect();
    let zip = ZipFiles {
        source,
        len,
        entries: kept,
        lower,
        record: rest
            .exe_version
            .map(|version| version.to_record().into_bytes()),
        executables,
    };
    Ok((zip, rest.fonts, rest.icon))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{LayeredFiles, MemoryFiles, open_memory_files_with};
    use crate::sideload::open_zip_file;
    use crate::sideload::test_support::{ZipFile, zip_files};
    use crate::stub_container::{container, registry as stub_registry};
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;

    /// A fresh scratch folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-zip-files-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn zip(&self, bytes: &[u8]) -> PathBuf {
            let path = self.0.join("game.zip");
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Shift-JIS bytes of `name`.
    fn sjis(name: &str) -> Vec<u8> {
        encoding_rs::SHIFT_JIS.encode(name).0.into_owned()
    }

    /// A game folder zipped as Japanese archivers do: a deflated and a stored entry, a Shift-JIS
    /// name, a container inside, a folder entry, a font and an icon beside `Data`.
    fn game_entries(sjis_name: &[u8]) -> Vec<ZipFile<'_>> {
        // The content outlives the call through the leak; the tests are short-lived.
        let leak = |bytes: Vec<u8>| -> &'static [u8] { Box::leak(bytes.into_boxed_slice()) };
        let se = leak(container(&[
            ("Step.ogg", b"OggS-step"),
            ("Jump.ogg", b"OggS-jump"),
        ]));
        let big = leak(b"deflate me ".repeat(500));
        vec![
            ZipFile::new(b"Game/Game.exe", b"MZ", false),
            ZipFile::new(b"Game/Font.ttf", b"font-bytes", false),
            ZipFile::new(b"Game/icon.png", b"png-bytes", true),
            ZipFile::new(b"Game/Data/", b"", false),
            ZipFile::new(b"Game/Data/BasicData/Game.dat", big, true),
            ZipFile::new(b"Game/Data/MapData/a.mps", b"map-a", false),
            ZipFile::new(b"Game/Data/MapData/B.MPS", b"map-b", true),
            ZipFile::new(sjis_name, "タイトル".as_bytes(), true),
            ZipFile::new(b"Game/Data/SE.stub", se, false),
        ]
    }

    /// Every file `files` shows from the root down, by path.
    fn tree(files: &dyn GameFiles) -> BTreeMap<String, Vec<u8>> {
        fn walk(files: &dyn GameFiles, dir: &str, into: &mut BTreeMap<String, Vec<u8>>) {
            for entry in files.list(dir) {
                match files.read(&entry) {
                    Some(bytes) => {
                        into.insert(entry, bytes);
                    }
                    None => walk(files, &entry, into),
                }
            }
        }
        let mut found = BTreeMap::new();
        walk(files, "", &mut found);
        found
    }

    #[test]
    #[cfg(all(feature = "archive-7z", feature = "archive-rar"))]
    fn a_7z_or_rar_game_opens_by_its_signature_with_its_archives_mounted_and_its_fonts() {
        use crate::archive_fixtures::{rar5, sevenz};
        let se = container(&[("Step.ogg", b"OggS-step"), ("Jump.ogg", b"OggS-jump")]);
        let files = [
            ("Game/Game.exe", b"MZ".to_vec()),
            ("Game/Font.ttf", b"font-bytes".to_vec()),
            ("Game/icon.png", b"png-bytes".to_vec()),
            ("Game/Data/BasicData/Game.dat", b"dat".repeat(900)),
            ("Game/Data/MapData/a.mps", b"map-a".to_vec()),
            ("Game/Data/SE.stub", se),
        ];
        let registry = stub_registry();
        let temp = TempDir::new();
        for (name, bytes) in [
            ("game.7z", sevenz(&files, true)),
            ("game.rar", rar5(&files, true)),
            // The bytes decide, not the name.
            ("game.bin", sevenz(&files, false)),
        ] {
            let path = temp.0.join(name);
            std::fs::write(&path, bytes).unwrap();
            let game =
                open_archive_game(&path, &registry).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(
                game.files.read("MapData/a.mps"),
                Some(b"map-a".to_vec()),
                "{name}"
            );
            assert_eq!(
                game.files.read("BasicData/Game.dat"),
                Some(b"dat".repeat(900)),
                "{name}"
            );
            assert_eq!(
                game.files.read("SE/Step.ogg"),
                Some(b"OggS-step".to_vec()),
                "{name}"
            );
            assert_eq!(game.fonts, vec![b"font-bytes".to_vec()], "{name}");
            assert_eq!(game.icon, Some(b"png-bytes".to_vec()), "{name}");
        }
        // A zip goes the lazy way it always did.
        let zipped = temp.zip(&zip_files(&[ZipFile::new(
            b"Data/BasicData/Game.dat",
            b"d",
            true,
        )]));
        let game = open_archive_game(&zipped, &registry).unwrap();
        assert_eq!(game.files.read("BasicData/Game.dat"), Some(b"d".to_vec()));
        // What is none of them, or missing, is an error that says so.
        let junk = temp.0.join("junk.7z");
        std::fs::write(&junk, b"not an archive").unwrap();
        assert!(open_archive_game(&junk, &registry).is_err());
        assert!(open_archive_game(&temp.0.join("missing.rar"), &registry).is_err());
    }

    #[test]
    fn serves_what_the_eager_reader_serves() {
        let name = {
            let mut name = b"Game/Data/Picture/".to_vec();
            name.extend(sjis("タイトル.png"));
            name
        };
        let temp = TempDir::new();
        let path = temp.zip(&zip_files(&game_entries(&name)));
        let registry = stub_registry();

        let eager = open_zip_file(&path).unwrap();
        let eager_files = open_memory_files_with(eager.files, &registry);
        let lazy = open_zip_game(&path, &registry).unwrap();

        let expected = tree(eager_files.as_ref());
        assert!(
            expected.contains_key("Picture/タイトル.png"),
            "{expected:?}"
        );
        assert!(expected.contains_key("SE/Step.ogg"), "{expected:?}");
        assert_eq!(tree(lazy.files.as_ref()), expected);
        for dir in [
            "",
            "MapData",
            "MapData/",
            "Picture",
            "SE",
            "Nowhere",
            "mapdata",
            "BasicData",
        ] {
            assert_eq!(lazy.files.list(dir), eager_files.list(dir), "list {dir:?}");
        }
        for path in [
            "mapdata/a.mps",
            "MapData/b.mps",
            "MapData/A.mps",
            "Game.exe",
        ] {
            assert_eq!(
                lazy.files.read(path),
                eager_files.read(path),
                "read {path:?}"
            );
        }
        assert_eq!(lazy.fonts, eager.fonts);
        assert_eq!(lazy.fonts, vec![b"font-bytes".to_vec()]);
        assert_eq!(lazy.icon, eager.icon);
        assert_eq!(lazy.icon.as_deref(), Some(&b"png-bytes"[..]));
    }

    #[test]
    fn a_stored_and_a_deflated_entry_read_back_whole_and_again() {
        let temp = TempDir::new();
        let path = temp.zip(&zip_files(&game_entries(b"Game/Data/x.png")));
        let game = open_zip_game(&path, &ContainerRegistry::builtin()).unwrap();
        let stored = game.files.read("MapData/a.mps");
        let deflated = game.files.read("BasicData/Game.dat");
        assert_eq!(stored.as_deref(), Some(&b"map-a"[..]));
        assert_eq!(deflated, Some(b"deflate me ".repeat(500)));
        // Nothing is kept between reads.
        assert_eq!(game.files.read("BasicData/Game.dat"), deflated);
        assert_eq!(game.files.read("MapData/a.mps"), stored);
        assert_eq!(game.files.read("MapData/none.mps"), None);
    }

    /// Without its own answer a zip is walked folder by folder and file by file, which takes
    /// minutes for a game of tens of thousands of files.
    #[test]
    fn a_zip_answers_for_its_protected_names_without_being_listed() {
        let temp = TempDir::new();
        let mut entries = game_entries(b"Game/Data/x.png");
        entries.push(ZipFile::new(b"Game/Data/Pic/a.ttf.wolfx", b"", false));
        let path = temp.zip(&zip_files(&entries));
        let registry = ContainerRegistry::builtin();
        let (zip, _) = open_zip_parts(&path, ArchiveNames::of(&registry)).unwrap();
        // A wrapped font alone does not count; any other such file is refused as the zip is read.
        assert_eq!(zip.has_protected_name(), Some(false));
    }

    #[test]
    fn a_patched_file_shadows_the_zip_entry() {
        let temp = TempDir::new();
        let path = temp.zip(&zip_files(&game_entries(b"Game/Data/x.png")));
        let game = open_zip_game(&path, &ContainerRegistry::builtin()).unwrap();
        let mut patch = MemoryFiles::new();
        patch.insert("MapData/a.mps", b"patched".to_vec());
        patch.insert("MapData/new.mps", b"added".to_vec());
        let layered = LayeredFiles::new(vec![Arc::new(patch), game.files]);
        assert_eq!(
            layered.read("MapData/a.mps").as_deref(),
            Some(&b"patched"[..])
        );
        assert_eq!(
            layered.read("MapData/new.mps").as_deref(),
            Some(&b"added"[..])
        );
        assert_eq!(
            layered.read("MapData/B.MPS").as_deref(),
            Some(&b"map-b"[..])
        );
        assert_eq!(
            layered.list("MapData"),
            ["MapData/B.MPS", "MapData/a.mps", "MapData/new.mps"]
        );
    }

    #[test]
    fn an_entry_that_cannot_be_unpacked_refuses_the_game_as_the_eager_reader_does() {
        let temp = TempDir::new();
        for entry in [
            ZipFile::new(b"Game/Data/MapData/c.mps", b"x", false).encrypted(),
            ZipFile::new(b"Game/Data/MapData/c.mps", b"x", false).with_method(99),
        ] {
            let mut entries = game_entries(b"Game/Data/x.png");
            entries.push(entry);
            let path = temp.zip(&zip_files(&entries));
            let eager = open_zip_file(&path).unwrap_err();
            let lazy = open_zip_game(&path, &ContainerRegistry::builtin())
                .err()
                .unwrap();
            assert_eq!(lazy, eager);
        }
    }

    #[test]
    fn a_damaged_entry_reads_as_absent_and_the_others_still_read() {
        let temp = TempDir::new();
        let mut bytes = zip_files(&game_entries(b"Game/Data/x.png"));
        let entries = crate::sideload::read_zip_directory(&bytes).unwrap();
        let damaged = entries
            .iter()
            .find(|entry| entry.name == "Game/Data/BasicData/Game.dat")
            .unwrap();
        let local = usize::try_from(damaged.offset()).unwrap();
        let start = local
            + usize::try_from(crate::sideload::local_data_start(&bytes[local..]).unwrap()).unwrap();
        bytes[start..start + 8].fill(0xff);
        let path = temp.zip(&bytes);
        let game = open_zip_game(&path, &ContainerRegistry::builtin()).unwrap();
        assert_eq!(game.files.read("BasicData/Game.dat"), None);
        assert_eq!(
            game.files.read("MapData/a.mps").as_deref(),
            Some(&b"map-a"[..])
        );
        assert!(
            game.files
                .list("BasicData")
                .contains(&"BasicData/Game.dat".to_owned())
        );
    }

    #[test]
    fn an_archive_without_a_game_or_a_file_is_refused() {
        let temp = TempDir::new();
        let missing = temp.0.join("missing.zip");
        assert!(open_zip_game(&missing, &ContainerRegistry::builtin()).is_err());
        let path = temp.zip(b"not a zip at all");
        assert!(open_zip_game(&path, &ContainerRegistry::builtin()).is_err());
    }
}
