// crates/wolf-host/src/zip_files.rs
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
use std::rc::Rc;
use std::sync::Arc;

use crate::containers::ContainerRegistry;
use crate::files::{GameFiles, layer_archives, list_in};
use crate::sideload::{
    SideloadError, ZipEntry, check_entry, ingest_with, read_zip_directory_from, read_zip_entry_from,
};
use crate::zip_source::{Cursor, ReadAt};

/// The files below a game's data root, read from a ZIP archive when asked for.
pub struct ZipFiles {
    source: Arc<dyn ReadAt>,
    len: u64,
    entries: BTreeMap<String, ZipEntry>,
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

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl GameFiles for ZipFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let entry = self.entries.get(path)?;
        let mut cursor = Cursor::new(Arc::clone(&self.source), self.len);
        read_zip_entry_from(&mut cursor, entry).ok()
    }

    /// Files directly inside `dir`, and the first level of its folders.
    fn list(&self, dir: &str) -> Vec<String> {
        list_in(&self.entries, dir)
    }
}

/// A game opened from a ZIP file.
pub struct ZipGame {
    /// The files below the data root, with each `.wolf` archive among them that `registry` claims
    /// mounted below the loose files.
    pub files: Rc<dyn GameFiles>,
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
    let (zip, fonts, icon) = open_zip_files(path)?;
    let archives: Vec<String> = zip
        .paths()
        .filter(|path| registry.is_container_name(path))
        .map(str::to_owned)
        .collect();
    let zip: Rc<dyn GameFiles> = Rc::new(zip);
    let files = if archives.is_empty() {
        zip
    } else {
        layer_archives(zip, &archives, registry)
    };
    Ok(ZipGame { files, fonts, icon })
}

/// The files of a ZIP game, its fonts and its icon.
type Opened = (ZipFiles, Vec<Vec<u8>>, Option<Vec<u8>>);

/// [`ZipFiles`] of the ZIP file at `path`, with the fonts and icon read from it.
fn open_zip_files(path: &Path) -> Result<Opened, SideloadError> {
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
        |relative, entry, want, read| {
            check_entry(entry)?;
            // Same key as `MemoryFiles::insert`: later entries replace earlier ones.
            let relative = crate::files::data_path(relative);
            let relative = relative.trim_start_matches("./").trim_start_matches('/');
            kept.insert(relative.to_owned(), entry.clone());
            want.then(|| read(entry)).transpose()
        },
    )?;
    let zip = ZipFiles {
        source,
        len,
        entries: kept,
    };
    Ok((zip, rest.fonts, rest.icon))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{LayeredFiles, MemoryFiles, open_memory_files_with};
    use crate::sideload::open_zip_file;
    use crate::sideload::test_support::{ZipFile, zip_files};
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;
    use wolf_parsers::archive_fixture::stored_v3_archive;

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
    /// name, an archive inside, a folder entry, a font and an icon beside `Data`.
    fn game_entries(sjis_name: &[u8]) -> Vec<ZipFile<'_>> {
        // The content outlives the call through the leak; the tests are short-lived.
        let leak = |bytes: Vec<u8>| -> &'static [u8] { Box::leak(bytes.into_boxed_slice()) };
        let se = leak(stored_v3_archive(&[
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
            ZipFile::new(b"Game/Data/SE.wolf", se, false),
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
    fn serves_what_the_eager_reader_serves() {
        let name = {
            let mut name = b"Game/Data/Picture/".to_vec();
            name.extend(sjis("タイトル.png"));
            name
        };
        let temp = TempDir::new();
        let path = temp.zip(&zip_files(&game_entries(&name)));
        let registry = ContainerRegistry::builtin();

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

    #[test]
    fn a_patched_file_shadows_the_zip_entry() {
        let temp = TempDir::new();
        let path = temp.zip(&zip_files(&game_entries(b"Game/Data/x.png")));
        let game = open_zip_game(&path, &ContainerRegistry::builtin()).unwrap();
        let mut patch = MemoryFiles::new();
        patch.insert("MapData/a.mps", b"patched".to_vec());
        patch.insert("MapData/new.mps", b"added".to_vec());
        let layered = LayeredFiles::new(vec![Rc::new(patch), game.files]);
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
