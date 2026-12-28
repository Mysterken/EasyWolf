//! What the command line names: a `.zip`, `.7z` or `.rar` archive, a game folder of any shape,
//! or nothing (the probed defaults of [`crate::asset_loader`]).

use std::path::{Path, PathBuf};

use wolf_host::ArchiveNames;
use wolf_host::sideload::{ArchiveKind, locate_game_dir_reading};

/// Where the game to run comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A `.zip`, `.7z` or `.rar` file.
    Archive(PathBuf),
    /// A folder on disk, to be checked by [`crate::asset_loader::discover_data_dir`]:
    /// the data directory found below the folder given, else the folder
    /// itself; `None` when no argument was given.
    Disk(Option<PathBuf>),
}

/// True if `path` names a `.zip`, `.7z` or `.rar` file.
pub fn is_archive(path: &Path) -> bool {
    path.is_file() && ArchiveKind::from_name(&path.to_string_lossy()).is_some()
}

/// The source the first command-line argument names. A game folder needs no
/// `/Data` appended: the data directory is searched for below it (a
/// release folder, a nested `Release/Game/Data`, a folder holding
/// `Data.wolf`), as for a dropped folder.
pub fn resolve(argument: Option<&Path>, names: ArchiveNames<'_>) -> Source {
    let Some(path) = argument else {
        return Source::Disk(None);
    };
    if is_archive(path) {
        return Source::Archive(path.to_path_buf());
    }
    let found = path
        .is_dir()
        .then(|| locate_game_dir_reading(path, names))
        .flatten()
        .map(|game| game.data_dir);
    Source::Disk(Some(found.unwrap_or_else(|| path.to_path_buf())))
}

/// `data_dir` with `-f <folder>` applied: the folder of that name standing
/// where the game's `Data` folder stands (beside it, when `data_dir` is a
/// folder called `Data`; inside it otherwise), when it exists. Game.exe reads
/// the game from `<folder>` instead of `Data`; a name that is no folder
/// leaves the data directory as found.
pub fn with_data_folder(data_dir: PathBuf, folder: Option<&str>) -> PathBuf {
    let Some(folder) = folder else {
        return data_dir;
    };
    let is_data = data_dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("Data"));
    let candidate = if is_data {
        data_dir.with_file_name(folder)
    } else {
        data_dir.join(folder)
    };
    if candidate.is_dir() {
        candidate
    } else {
        data_dir
    }
}

/// The folder user data lives in: `$XDG_DATA_HOME`, else `~/.local/share`,
/// else (on Windows) `%LOCALAPPDATA%`.
pub fn data_home() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .or_else(|| var("LOCALAPPDATA").map(PathBuf::from))
}

/// The folder the saves of the game in the archive `zip` go to: `Game.saves`
/// beside `Game.zip` when that can be made, else `easywolf/saves/<slug>`
/// below `data_home` (the games of a read-only folder, a download folder
/// owned by another user). `None` when neither is possible.
pub fn archive_save_dir(zip: &Path, slug: &str, data_home: Option<&Path>) -> Option<PathBuf> {
    let beside = zip.with_extension("saves");
    if std::fs::create_dir_all(&beside).is_ok() {
        return Some(beside);
    }
    fallback_save_dir(zip, slug, data_home)
}

/// Whose saves a folder among the player's data holds: the file beside it, and the folder of
/// another game that suggests the same name.
struct Fallback {
    shared: PathBuf,
    owner: PathBuf,
    /// The shared folder as it was before it had an owner.
    before: PathBuf,
    own: PathBuf,
    /// The name of this game's archive.
    name: String,
}

impl Fallback {
    fn new(zip: &Path, slug: &str, data_home: &Path) -> Self {
        let saves = data_home.join("easywolf/saves");
        let name = zip
            .file_stem()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        Self {
            shared: saves.join(slug),
            owner: saves.join(format!("{slug}.owner")),
            before: saves.join(format!("{slug}.before-split")),
            own: saves.join(format!("{slug}-{hash:08x}")),
            name,
        }
    }

    fn is_another_games(&self) -> bool {
        std::fs::read_to_string(&self.owner)
            .is_ok_and(|owner| !owner.is_empty() && owner != self.name)
    }

    /// Writes this game down as the owner, flushed and in one step.
    fn claim(&self) -> std::io::Result<()> {
        use std::io::Write;
        let temporary = self.owner.with_extension("owner-new");
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(self.name.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temporary, &self.owner)
    }
}

/// Copies the folder `from` to `to`, which appears whole or not at all.
fn copy_whole(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut staging = to.as_os_str().to_owned();
    staging.push(".copying");
    let staging = PathBuf::from(staging);
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    wolf_host::library::copy_tree(from, &staging)?;
    std::fs::rename(&staging, to)
}

/// `easywolf/saves/<slug>` below `data_home`, made. It belongs to the game that asked for it
/// first; another one with the same name is given a folder of its own, which starts from what
/// the shared one held before anyone owned it, so that neither writes over the other's saves.
/// `None` when a folder or a copy cannot be made.
pub fn fallback_save_dir(zip: &Path, slug: &str, data_home: Option<&Path>) -> Option<PathBuf> {
    let fallback = Fallback::new(zip, slug, data_home?);
    if fallback.is_another_games() {
        if !fallback.own.is_dir() && fallback.before.is_dir() {
            copy_whole(&fallback.before, &fallback.own).ok()?;
        }
        std::fs::create_dir_all(&fallback.own).ok()?;
        return Some(fallback.own);
    }
    std::fs::create_dir_all(&fallback.shared).ok()?;
    let unclaimed = std::fs::read_to_string(&fallback.owner).map_or(true, |owner| owner.is_empty());
    if unclaimed {
        let held =
            std::fs::read_dir(&fallback.shared).is_ok_and(|mut files| files.next().is_some());
        // Without the copy for others the folder is not claimed yet: it is tried again, and the
        // game plays on its saves meanwhile.
        let kept = !held
            || fallback.before.is_dir()
            || copy_whole(&fallback.shared, &fallback.before).is_ok();
        if kept && let Err(error) = fallback.claim() {
            log::warn!("{} could not be written: {error}", fallback.owner.display());
        }
    }
    Some(fallback.shared)
}

/// The folder [`archive_save_dir`] gave the game in `zip`, without making one: `None` when the
/// game has not been played.
pub fn existing_archive_save_dir(
    zip: &Path,
    slug: &str,
    data_home: Option<&Path>,
) -> Option<PathBuf> {
    let beside = zip.with_extension("saves");
    if beside.is_dir() {
        return Some(beside);
    }
    let fallback = Fallback::new(zip, slug, data_home?);
    // Before another game's namesake has a folder of its own, it is what it will start from.
    let dir = match (fallback.is_another_games(), fallback.own.is_dir()) {
        (true, true) => fallback.own,
        (true, false) => fallback.before,
        (false, _) => fallback.shared,
    };
    dir.is_dir().then_some(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::sideload::test_support::zip;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("easywolf-launch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn the_data_folder_flag_swaps_data_for_a_folder_beside_it() {
        let root = scratch_dir("dataflag");
        std::fs::create_dir_all(root.join("Game/Data/BasicData")).unwrap();
        std::fs::create_dir_all(root.join("Game/Data2/BasicData")).unwrap();
        let data = root.join("Game/Data");
        assert_eq!(with_data_folder(data.clone(), None), data);
        assert_eq!(
            with_data_folder(data.clone(), Some("Data2")),
            root.join("Game/Data2")
        );
        // A folder that is not there leaves the data directory as it is.
        assert_eq!(with_data_folder(data.clone(), Some("Nope")), data);
        // A game folder that is not called Data holds the folder inside.
        let game = root.join("Game");
        assert_eq!(
            with_data_folder(game.clone(), Some("Data2")),
            root.join("Game/Data2")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn no_argument_keeps_the_probed_defaults() {
        assert_eq!(resolve(None, ArchiveNames::BUILTIN), Source::Disk(None));
    }

    #[test]
    fn a_7z_or_rar_file_is_an_archive_whatever_the_case() {
        let root = scratch_dir("seven");
        for name in ["game.7z", "GAME.7Z", "game.rar", "Game.RaR"] {
            let path = root.join(name);
            write(&path, b"x");
            assert_eq!(
                resolve(Some(&path), ArchiveNames::BUILTIN),
                Source::Archive(path.clone()),
                "{name}"
            );
        }
        // Not an archive by name: a folder, or a file that is none of the three.
        let folder = root.join("folder.rar");
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            resolve(Some(&folder), ArchiveNames::BUILTIN),
            Source::Disk(Some(folder))
        );
        let other = root.join("game.tar");
        write(&other, b"x");
        assert_eq!(
            resolve(Some(&other), ArchiveNames::BUILTIN),
            Source::Disk(Some(other))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_zip_file_is_an_archive_whatever_the_case() {
        let root = scratch_dir("zip");
        let lower = root.join("game.zip");
        let upper = root.join("GAME.ZIP");
        write(&lower, &zip(&[(b"BasicData/Game.dat", b"x", true)]));
        write(&upper, b"x");
        assert_eq!(
            resolve(Some(&lower), ArchiveNames::BUILTIN),
            Source::Archive(lower.clone())
        );
        assert_eq!(
            resolve(Some(&upper), ArchiveNames::BUILTIN),
            Source::Archive(upper)
        );
        // A missing zip, or a folder named like one, is not an archive.
        let missing = root.join("missing.zip");
        assert_eq!(
            resolve(Some(&missing), ArchiveNames::BUILTIN),
            Source::Disk(Some(missing))
        );
        let folder = root.join("folder.zip");
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            resolve(Some(&folder), ArchiveNames::BUILTIN),
            Source::Disk(Some(folder))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_nested_game_folder_resolves_to_its_data_directory() {
        let root = scratch_dir("nested");
        write(&root.join("Release/Game/Game.exe"), b"MZ");
        write(&root.join("Release/Game/Data/BasicData/Game.dat"), b"x");
        write(&root.join("Plain/MapData/a.mps"), b"x");
        write(&root.join("Packed/Game/Data.wolf"), b"x");
        let data = |name: &str| match resolve(Some(&root.join(name)), ArchiveNames::BUILTIN) {
            Source::Disk(dir) => dir.unwrap(),
            Source::Archive(path) => panic!("{}", path.display()),
        };
        assert_eq!(data("Release"), root.join("Release/Game/Data"));
        assert_eq!(data("Release/Game"), root.join("Release/Game/Data"));
        // Already a data directory: itself.
        assert_eq!(data("Release/Game/Data"), root.join("Release/Game/Data"));
        // A folder holding `Data.wolf` is the data directory.
        assert_eq!(data("Packed"), root.join("Packed/Game"));
        // No `BasicData/Game.dat` below: the folder as given.
        assert_eq!(data("Plain"), root.join("Plain"));
        // Archives another registry reads name the data directory for it.
        write(&root.join("Named/Game/GamePro.exe"), b"MZ");
        write(&root.join("Named/Game/Data/BasicData.data"), b"x");
        let registry = wolf_host::sideload::test_support::registry_reading("data");
        assert_eq!(
            resolve(Some(&root.join("Named")), ArchiveNames::of(&registry)),
            Source::Disk(Some(root.join("Named/Game/Data")))
        );
        assert_eq!(data("Named"), root.join("Named"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nested_games_pass_the_data_directory_check() {
        let root = scratch_dir("checked");
        write(&root.join("Game/Data/BasicData/Game.dat"), b"x");
        let Source::Disk(Some(dir)) = resolve(Some(&root), ArchiveNames::BUILTIN) else {
            panic!("a folder");
        };
        assert!(crate::asset_loader::is_data_dir(
            &dir,
            &wolf_host::ContainerRegistry::builtin()
        ));
        assert_eq!(
            crate::asset_loader::discover_data_dir(
                Some(&dir),
                &wolf_host::ContainerRegistry::builtin()
            ),
            Some(dir)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn archive_saves_go_beside_the_zip_else_to_the_data_home() {
        let root = scratch_dir("saves");
        let zip_path = root.join("Fixture Game.zip");
        let beside = archive_save_dir(&zip_path, "fixture-game", Some(&root.join("home")));
        assert_eq!(beside, Some(root.join("Fixture Game.saves")));
        assert!(root.join("Fixture Game.saves").is_dir());

        // A file where the folder would go: it cannot be made.
        write(&root.join("Blocked.saves"), b"x");
        let home = root.join("home");
        assert_eq!(
            archive_save_dir(&root.join("Blocked.zip"), "blocked", Some(&home)),
            Some(home.join("easywolf/saves/blocked"))
        );
        assert_eq!(
            archive_save_dir(&root.join("Blocked.zip"), "blocked", None),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_games_of_one_name_never_write_one_fallback_folder() {
        let dir = scratch_dir("fallback");
        let data = dir.join("data");
        let shared = data.join("easywolf/saves/game");
        write(&shared.join("Save/SaveData01.sav"), b"mixed");
        let (star, moon) = (dir.join("星.zip"), dir.join("月.zip"));
        let first = fallback_save_dir(&star, "game", Some(&data)).unwrap();
        assert_eq!(first, shared, "a game alone stays where it was");
        write(&first.join("Save/SaveData01.sav"), b"star");
        let second = fallback_save_dir(&moon, "game", Some(&data)).unwrap();
        assert_ne!(second, shared);
        let read = |folder: &Path| std::fs::read(folder.join("Save/SaveData01.sav")).unwrap();
        assert_eq!(read(&second), b"mixed");
        assert_eq!(read(&first), b"star");
        assert_eq!(
            fallback_save_dir(&moon, "game", Some(&data)),
            Some(second.clone())
        );
        assert_eq!(
            existing_archive_save_dir(&moon, "game", Some(&data)),
            Some(second)
        );
        assert_eq!(
            existing_archive_save_dir(&star, "game", Some(&data)),
            Some(first)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_game_added_after_a_fresh_one_starts_empty() {
        let dir = scratch_dir("fallback-fresh");
        let data = dir.join("data");
        let first = fallback_save_dir(&dir.join("星.zip"), "game", Some(&data)).unwrap();
        write(&first.join("Save/SaveData01.sav"), b"star");
        let second = fallback_save_dir(&dir.join("月.zip"), "game", Some(&data)).unwrap();
        assert!(!second.join("Save").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
