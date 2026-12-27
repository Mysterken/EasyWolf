//! A `.zip`, `.7z` or `.rar` archive of a game, unpacked into a temporary folder that
//! [`wolf_packer::discovery::Game::discover`] can read: `--pack` and the shelf's Export sheet take an
//! archive as they take a folder.
//!
//! The archive is read through the same sources the library imports with (`wolf_host`), so the
//! same formats, the same refusals and the same idea of where the game is inside it count here:
//! [`find_data_root`] names the folder that holds the `Data` folder (or `Data.wolf`), however many
//! wrapper folders surround it. What is unpacked is what a release is made of: the `Data` folder,
//! the `.wolf` archives, `Game.exe`, `Game.ini`, `easywolf.toml`, the `.sf2` `SoundFonts` and the
//! documents beside them. The folder is deleted when [`Unpacked`] is dropped, so it must be kept for as long as the
//! packaging reads the game.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use wolf_host::import::{GameSource, MAX_ENTRIES};
use wolf_host::sideload::{
    ArchiveKind, RootKind, find_data_root, game_count, normalize_path, refusal_for_paths,
};
use wolf_packer::discovery::PACK_CONFIG_FILE;

/// What an unpack is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Everything a release holds: what packaging reads.
    Release,
    /// Only what the Export sheet shows (`Game.exe`, `Game.ini`, `easywolf.toml` and
    /// `BasicData/Game.dat`); each
    /// `.wolf` archive is an empty placeholder, so that the folder is still a game's. Cheap even
    /// for a big archive.
    Preview,
}

/// What an archive holds of the game, counted from its listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    /// The files of the `Data` folder.
    pub data_files: usize,
    /// The `.wolf` archives beside it.
    pub archives: usize,
    /// The bytes of both, as the archive lists them.
    pub bytes: u64,
}

/// An archive unpacked to a temporary folder, which goes with the value.
#[derive(Debug)]
pub struct Unpacked {
    /// The game's folder, below the temporary one: named for the game, so that a game that does not
    /// name itself is still called by it.
    pub root: PathBuf,
    /// What the archive holds.
    pub stats: Stats,
    /// Deleted on drop.
    _dir: TempDir,
}

/// Whether `path` is a file named like a `.zip`, `.7z` or `.rar` archive (any case).
pub fn is_archive(path: &Path) -> bool {
    path.is_file()
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| ArchiveKind::from_name(name).is_some())
}

/// The archive file at `path` as a list of files.
fn open_source(path: &Path) -> Result<Box<dyn GameSource>, String> {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let kind = ArchiveKind::from_name(&name)
        .ok_or_else(|| format!("{name} is not a .zip, .7z or .rar archive"))?;
    let file = File::open(path).map_err(|error| format!("{name} could not be opened: {error}"))?;
    let unreadable = |error: String| format!("{name} could not be read: {error}");
    match kind {
        ArchiveKind::Zip => Ok(Box::new(
            wolf_host::zip_source::ZipSource::from_file(file).map_err(unreadable)?,
        )),
        #[cfg(feature = "archive-7z")]
        ArchiveKind::SevenZ => Ok(Box::new(
            wolf_host::sevenz_source::SevenZSource::from_file(file).map_err(unreadable)?,
        )),
        #[cfg(feature = "archive-rar")]
        ArchiveKind::Rar => Ok(Box::new(
            wolf_host::rar_source::RarSource::from_file(file).map_err(unreadable)?,
        )),
        #[cfg(not(feature = "archive-7z"))]
        ArchiveKind::SevenZ => Err(format!("{name} is a .7z, which this build does not read")),
        #[cfg(not(feature = "archive-rar"))]
        ArchiveKind::Rar => Err(format!("{name} is a .rar, which this build does not read")),
    }
}

/// `path` without `prefix`, the letter case of the two ignored; `None` when it is not below it.
fn below<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let head = path.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &path[prefix.len()..])
}

fn has_extension(name: &str, wanted: &[&str]) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| wanted.iter().any(|want| ext.eq_ignore_ascii_case(want)))
}

/// Whether a file at the top of the game's folder belongs in a release.
fn is_release_file(name: &str) -> bool {
    name.eq_ignore_ascii_case("Game.exe")
        || name.eq_ignore_ascii_case("Game.ini")
        || name.eq_ignore_ascii_case(PACK_CONFIG_FILE)
        || has_extension(name, &["wolf", "sf2", "txt", "md", "html", "htm"])
}

/// A folder name for the game: the last folder of `prefix` (`MyGame/` gives `MyGame`), else the
/// archive's own name without its extension, else `Game`.
fn folder_name(prefix: &str, archive: &Path) -> String {
    let named = prefix
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            archive
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    // One plain folder name: nothing that names another place, nothing a file system refuses.
    let clean: String = named
        .chars()
        .map(|ch| {
            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let clean = clean.trim().trim_end_matches('.').trim();
    if clean.is_empty() {
        "Game".to_owned()
    } else {
        clean.to_owned()
    }
}

/// The part of the archive that is the game, and where each of its files goes.
struct Layout {
    /// The folder holding the game's files: empty, or `/`-terminated.
    game: String,
    /// The folder holding `BasicData`, when the `Data` folder is loose in the archive.
    data: Option<String>,
}

impl Layout {
    /// Where the file `path` (normalized) goes below the game's folder; `None` for what a release
    /// does not hold.
    fn destination(&self, path: &str) -> Option<String> {
        // The Data folder, whatever it is called in the archive, is `Data` out of it.
        if let Some(data) = &self.data
            && let Some(rest) = below(path, data)
        {
            return Some(format!("Data/{rest}"));
        }
        let rest = below(path, &self.game)?;
        // The packer leaves save files out and names them, or packs them when asked to.
        if has_extension(rest, &["sav"]) {
            return Some(match rest.split_once('/') {
                Some((first, inside)) if first.eq_ignore_ascii_case("data") => {
                    format!("Data/{inside}")
                }
                _ => rest.to_owned(),
            });
        }
        if let Some((first, rest)) = rest.split_once('/') {
            // A `Data` folder beside a `Data.wolf`.
            return (self.data.is_none() && first.eq_ignore_ascii_case("data"))
                .then(|| format!("Data/{rest}"));
        }
        is_release_file(rest).then(|| rest.to_owned())
    }
}

/// Where the game is in the archive whose files are `paths`.
fn layout_of(paths: &[Option<String>]) -> Result<Layout, String> {
    let root = find_data_root(paths.iter().flatten().map(String::as_str));
    match root.kind {
        RootKind::Unknown => Err(
            "No WOLF RPG game found in the archive (no BasicData/Game.dat \
             and no Data.wolf)."
                .to_owned(),
        ),
        RootKind::Loose => {
            let trimmed = root.prefix.trim_end_matches('/');
            // The folder that holds the `Data` folder.
            let game = trimmed.rfind('/').map_or("", |at| &root.prefix[..=at]);
            Ok(Layout {
                game: game.to_owned(),
                data: Some(root.prefix.clone()),
            })
        }
        RootKind::Archive => Ok(Layout {
            game: root.prefix,
            data: None,
        }),
    }
}

/// Unpacks the archive at `archive` as `scope` says into a folder of its own.
///
/// # Errors
/// A sentence: the archive cannot be read, holds no game or several, is a game that cannot be
/// played (its refusal), or the disk is full.
pub fn unpack(archive: &Path, scope: Scope) -> Result<Unpacked, String> {
    let source = open_source(archive)?;
    let entries = source.list()?;
    if entries.len() > MAX_ENTRIES {
        return Err(format!(
            "The archive lists more than {MAX_ENTRIES} files; pick the game's own archive."
        ));
    }
    let paths: Vec<String> = entries.iter().map(|entry| entry.path.clone()).collect();
    if let Some(refusal) = refusal_for_paths(&paths) {
        return Err(refusal.to_string());
    }
    let normalized: Vec<Option<String>> = paths.iter().map(|path| normalize_path(path)).collect();
    let layout = layout_of(&normalized)?;
    if game_count(&paths) > 1 {
        return Err("There is more than one game in the archive; pack one game at a time.".into());
    }

    let dir = tempfile::Builder::new()
        .prefix("easywolf-pack-")
        .tempdir()
        .map_err(|error| format!("no temporary folder: {error}"))?;
    let root = dir.path().join(folder_name(&layout.game, archive));
    let failed = |path: &Path, error: &dyn std::fmt::Display| {
        format!("{} could not be unpacked: {error}", path.display())
    };
    fs::create_dir_all(&root).map_err(|error| failed(&root, &error))?;
    let mut stats = Stats::default();
    // In the archive's order: a solid archive is decoded forward.
    for (index, path) in normalized.iter().enumerate() {
        let Some(destination) = path.as_deref().and_then(|path| layout.destination(path)) else {
            continue;
        };
        if destination.starts_with("Data/") {
            stats.data_files += 1;
            stats.bytes += entries[index].size;
        } else if has_extension(&destination, &["wolf"]) {
            stats.archives += 1;
            stats.bytes += entries[index].size;
        }
        let wanted = match scope {
            Scope::Release => true,
            Scope::Preview => {
                let name = destination.rsplit('/').next().unwrap_or(&destination);
                name.eq_ignore_ascii_case("Game.exe")
                    || name.eq_ignore_ascii_case("Game.ini")
                    || destination.eq_ignore_ascii_case(PACK_CONFIG_FILE)
                    || destination.eq_ignore_ascii_case("Data/BasicData/Game.dat")
            }
        };
        // A preview keeps the archives as empty files: the folder is then still a game's.
        let placeholder = !wanted && has_extension(&destination, &["wolf"]);
        if !wanted && !placeholder {
            continue;
        }
        let target = root.join(&destination);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| failed(parent, &error))?;
        }
        let mut out = File::create(&target).map_err(|error| failed(&target, &error))?;
        if wanted {
            let mut reader = source
                .open(index)
                .map_err(|error| failed(Path::new(&destination), &error))?;
            io::copy(&mut reader, &mut out).map_err(|error| failed(&target, &error))?;
        }
    }
    if stats.data_files == 0 && stats.archives == 0 {
        return Err("The archive holds no Data folder and no .wolf archive.".to_owned());
    }
    Ok(Unpacked {
        root,
        stats,
        _dir: dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::sideload::test_support::zip;

    fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    /// The files of a small loose game below `wrapper` (empty, or `Folder/`).
    fn loose_game(wrapper: &str) -> Vec<(String, Vec<u8>)> {
        [
            ("Data/BasicData/Game.dat", &b"not a real Game.dat"[..]),
            ("Data/MapData/Map1.mps", b"map"),
            ("Game.exe", b"MZ not a real exe"),
            ("Game.ini", b"[Game]\r\n"),
            ("Readme.txt", b"read me"),
            ("font.sf2", b"sound"),
            ("Save/Save01.sav", b"a save"),
            ("Setup.exe", b"installer"),
        ]
        .into_iter()
        .map(|(name, bytes)| (format!("{wrapper}{name}"), bytes.to_vec()))
        .collect()
    }

    fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        let entries: Vec<(&[u8], &[u8], bool)> = files
            .iter()
            .map(|(name, bytes)| (name.as_bytes(), bytes.as_slice(), true))
            .collect();
        zip(&entries)
    }

    fn scratch() -> TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_zip_is_unpacked_with_the_files_of_a_release_and_no_more() {
        let temp = scratch();
        let archive = write(temp.path(), "My Game.zip", &zip_of(&loose_game("MyGame/")));
        let unpacked = unpack(&archive, Scope::Release).unwrap();
        assert_eq!(unpacked.root.file_name().unwrap(), "MyGame");
        let root = &unpacked.root;
        assert!(root.join("Data/BasicData/Game.dat").is_file());
        assert!(root.join("Data/MapData/Map1.mps").is_file());
        assert!(root.join("Game.exe").is_file());
        assert!(root.join("Game.ini").is_file());
        assert!(root.join("Readme.txt").is_file());
        assert!(root.join("font.sf2").is_file());
        assert!(
            root.join("Save/Save01.sav").is_file(),
            "saves are unpacked for the packer to leave out by name"
        );
        assert!(!root.join("Setup.exe").exists());
        assert_eq!(
            unpacked.stats,
            Stats {
                data_files: 2,
                archives: 0,
                bytes: 19 + 3,
            }
        );
    }

    #[test]
    fn the_folder_is_deleted_with_the_value() {
        let temp = scratch();
        let archive = write(temp.path(), "g.zip", &zip_of(&loose_game("")));
        let unpacked = unpack(&archive, Scope::Release).unwrap();
        let root = unpacked.root.clone();
        assert!(root.is_dir());
        drop(unpacked);
        assert!(!root.exists());
    }

    #[test]
    fn a_game_with_no_folder_of_its_own_is_named_for_the_archive() {
        let temp = scratch();
        let archive = write(
            temp.path(),
            "Fancy Quest v1.2.zip",
            &zip_of(&loose_game("")),
        );
        let unpacked = unpack(&archive, Scope::Release).unwrap();
        assert_eq!(unpacked.root.file_name().unwrap(), "Fancy Quest v1.2");
    }

    #[test]
    fn a_data_folder_of_another_name_or_case_becomes_data() {
        let temp = scratch();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("G/data/BasicData/Game.dat".into(), b"x".to_vec()),
            ("G/DATA/MapData/a.mps".into(), b"y".to_vec()),
        ];
        let archive = write(temp.path(), "g.zip", &zip_of(&files));
        let unpacked = unpack(&archive, Scope::Release).unwrap();
        assert!(unpacked.root.join("Data/BasicData/Game.dat").is_file());
        assert!(unpacked.root.join("Data/MapData/a.mps").is_file());
    }

    #[test]
    fn a_data_wolf_game_keeps_its_archives_and_its_loose_data_folder() {
        let temp = scratch();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("G/Data.wolf".into(), b"archive".to_vec()),
            ("G/MapData.wolf".into(), b"maps".to_vec()),
            ("G/Game.exe".into(), b"MZ".to_vec()),
            ("G/Data/Extra/pic.png".into(), b"png".to_vec()),
            ("G/Notes/other.txt".into(), b"no".to_vec()),
        ];
        let archive = write(temp.path(), "g.zip", &zip_of(&files));
        let unpacked = unpack(&archive, Scope::Release).unwrap();
        let root = &unpacked.root;
        assert!(root.join("Data.wolf").is_file());
        assert!(root.join("MapData.wolf").is_file());
        assert!(root.join("Data/Extra/pic.png").is_file());
        assert!(!root.join("Notes").exists());
        assert_eq!(unpacked.stats.archives, 2);
        assert_eq!(unpacked.stats.data_files, 1);
    }

    #[test]
    fn a_preview_unpacks_only_what_the_sheet_shows() {
        let temp = scratch();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("G/Data/BasicData/Game.dat".into(), b"title".to_vec()),
            ("G/Data/MapData/Map1.mps".into(), b"map".to_vec()),
            ("G/Game.exe".into(), b"MZ".to_vec()),
            ("G/Data.wolf".into(), b"big".to_vec()),
        ];
        let archive = write(temp.path(), "g.zip", &zip_of(&files));
        let unpacked = unpack(&archive, Scope::Preview).unwrap();
        let root = &unpacked.root;
        assert_eq!(
            fs::read(root.join("Data/BasicData/Game.dat")).unwrap(),
            b"title"
        );
        assert_eq!(fs::read(root.join("Game.exe")).unwrap(), b"MZ");
        assert_eq!(fs::metadata(root.join("Data.wolf")).unwrap().len(), 0);
        assert!(
            !root.join("Data/MapData").exists(),
            "the rest is not unpacked"
        );
        assert_eq!(unpacked.stats.archives, 1);
        assert_eq!(unpacked.stats.data_files, 2);
    }

    #[test]
    fn an_archive_with_no_game_or_with_several_is_refused() {
        let temp = scratch();
        let none = zip_of(&[("readme.txt".into(), b"hi".to_vec())]);
        let error = unpack(&write(temp.path(), "none.zip", &none), Scope::Release).unwrap_err();
        assert!(error.contains("No WOLF RPG game"), "{error}");
        let two = zip_of(&[
            ("A/Data/BasicData/Game.dat".into(), b"a".to_vec()),
            ("A/Game.exe".into(), b"MZ".to_vec()),
            ("B/Data/BasicData/Game.dat".into(), b"b".to_vec()),
            ("B/Game.exe".into(), b"MZ".to_vec()),
        ]);
        let error = unpack(&write(temp.path(), "two.zip", &two), Scope::Release).unwrap_err();
        assert!(error.contains("more than one game"), "{error}");
        let error =
            unpack(&write(temp.path(), "bad.zip", b"not a zip"), Scope::Release).unwrap_err();
        assert!(error.contains("bad.zip"), "{error}");
        let error = unpack(&temp.path().join("missing.zip"), Scope::Release).unwrap_err();
        assert!(error.contains("missing.zip"), "{error}");
    }

    #[test]
    fn paths_that_leave_the_folder_are_not_unpacked() {
        let temp = scratch();
        let files: Vec<(String, Vec<u8>)> = vec![
            ("G/Data/BasicData/Game.dat".into(), b"x".to_vec()),
            ("G/Data/../../escape.txt".into(), b"no".to_vec()),
            ("../Game.ini".into(), b"no".to_vec()),
        ];
        let archive = write(temp.path(), "g.zip", &zip_of(&files));
        let unpacked = unpack(&archive, Scope::Release).unwrap();
        let outside = unpacked.root.parent().unwrap();
        assert!(!outside.join("escape.txt").exists());
        assert!(!outside.join("Game.ini").exists());
        assert!(!unpacked.root.join("Game.ini").exists());
    }

    #[test]
    fn only_archives_are_archives() {
        let temp = scratch();
        assert!(is_archive(&write(temp.path(), "a.ZIP", b"")));
        assert!(is_archive(&write(temp.path(), "a.7z", b"")));
        assert!(is_archive(&write(temp.path(), "a.rar", b"")));
        assert!(!is_archive(&write(temp.path(), "a.txt", b"")));
        assert!(!is_archive(&temp.path().join("gone.zip")));
        let folder = temp.path().join("folder.zip");
        fs::create_dir(&folder).unwrap();
        assert!(
            !is_archive(&folder),
            "a folder named like an archive is a folder"
        );
    }

    #[cfg(feature = "archive-7z")]
    #[test]
    fn a_7z_is_unpacked_the_same_way() {
        let temp = scratch();
        let files = loose_game("MyGame/");
        let bytes = wolf_host::archive_fixtures::sevenz(&files, true);
        let unpacked = unpack(&write(temp.path(), "g.7z", &bytes), Scope::Release).unwrap();
        assert_eq!(unpacked.root.file_name().unwrap(), "MyGame");
        assert!(unpacked.root.join("Data/BasicData/Game.dat").is_file());
        assert!(unpacked.root.join("Game.exe").is_file());
        assert!(!unpacked.root.join("Setup.exe").exists());
    }

    #[cfg(feature = "archive-rar")]
    #[test]
    fn a_rar_is_unpacked_the_same_way() {
        let temp = scratch();
        let files = loose_game("MyGame/");
        let bytes = wolf_host::archive_fixtures::rar5(&files, false);
        let unpacked = unpack(&write(temp.path(), "g.rar", &bytes), Scope::Release).unwrap();
        assert_eq!(unpacked.root.file_name().unwrap(), "MyGame");
        assert!(unpacked.root.join("Data/MapData/Map1.mps").is_file());
        assert!(unpacked.root.join("Readme.txt").is_file());
    }
}
