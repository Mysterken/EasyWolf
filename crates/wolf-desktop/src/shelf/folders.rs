//! Where the games of the shelf are and where their saves go, on this computer.

use wolf_text::tr;
use std::path::{Path, PathBuf};

use wolf_host::library::{AppFolders, LibraryLocation, LinkedGames, game_folder};
use wolf_host::sideload::GameDescriptor;
use wolf_host::{ArchiveNames, resolve_ignoring_case};

use crate::launch::{self, Source};

/// The file listing the games used where they are, in the library's own folder.
const LINKS_FILE: &str = "linked_games.txt";

/// The library's folders on a computer: `Games` below the root, and the list of the games the
/// player uses where they are.
pub(super) struct ShelfFolders {
    games: AppFolders,
    links: PathBuf,
}

impl ShelfFolders {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            games: AppFolders::new(Some(root.to_path_buf()))
                .labeled(tr::messages_games_folder())
                .making_folders(),
            links: root.join(LINKS_FILE),
        }
    }
}

impl LibraryLocation for ShelfFolders {
    fn game_dirs(&self) -> Vec<PathBuf> {
        self.games.game_dirs()
    }

    fn media_marker_root(&self) -> Option<PathBuf> {
        self.games.media_marker_root()
    }

    fn soundfont_dirs(&self) -> Vec<PathBuf> {
        self.games.soundfont_dirs()
    }

    fn describe(&self) -> String {
        self.games.describe()
    }

    fn prepare(&self) {
        self.games.prepare();
    }

    fn linked_games(&self) -> Option<LinkedGames> {
        Some(LinkedGames::new(self.links.clone()))
    }
}

/// The folder a player opens to see `game`: the game's own, or the folder its archive is in.
pub(super) fn game_folder_of(game: &GameDescriptor) -> Option<PathBuf> {
    let path = &game.source_path;
    if path.is_dir() {
        Some(path.clone())
    } else {
        path.parent()
            .filter(|parent| parent.is_dir())
            .map(Path::to_path_buf)
    }
}

/// The folder the saves of `game` are in when the player runs it, whether it is there yet or not:
/// `Save` in a game folder, and for an archive the saves folder that exists. `None` for an
/// archive that was never played and for a game that cannot be found. Only reads.
pub(super) fn save_folder_of(
    game: &GameDescriptor,
    names: ArchiveNames<'_>,
    data_home: Option<&Path>,
) -> Option<PathBuf> {
    match launch::resolve(Some(&game.source_path), names) {
        Source::Archive(path) => {
            let slug = GameDescriptor::slug_for(&path, true, Some(&game.title));
            launch::existing_archive_save_dir(&path, &slug, data_home)
        }
        Source::Disk(data_dir) => {
            let folder = data_dir.as_deref().and_then(game_folder)?;
            folder.is_dir().then(|| {
                resolve_ignoring_case(folder, "Save").unwrap_or_else(|| folder.join("Save"))
            })
        }
    }
}

/// Whether a game could write its saves into `saves` (which may not be there yet): the folder, or
/// the one it would be made in, takes a new file, and no save already there is read-only. A probe
/// file is made and removed again; nothing else is touched.
pub(super) fn can_save_into(saves: &Path) -> bool {
    let target = if saves.exists() {
        saves
    } else if let Some(parent) = saves.parent() {
        parent
    } else {
        return false;
    };
    if !target.is_dir() {
        return false;
    }
    let locked = std::fs::read_dir(saves)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().readonly())
        });
    let probe = target.join(format!(".easywolf-write-test-{}", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .is_ok();
    if written {
        let _ = std::fs::remove_file(&probe);
    }
    written && !locked
}
