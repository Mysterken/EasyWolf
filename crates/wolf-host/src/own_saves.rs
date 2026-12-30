//! The saves a game brought with it: a `Save` folder of its own, which the player is asked once
//! whether to import. Only read; the game's files are never changed.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::import::{MAX_ENTRIES, SourceEntry};
use crate::library::game_folder;
use crate::saves::{SYSTEM_FILE, is_save_file, plan_import};
use crate::sideload::{GameDescriptor, locate_game_dir_reading};
use crate::zip_source::ZipSource;
use crate::{ArchiveNames, game_source::GameSource};

/// How far below a `Save` folder files are looked for.
const MAX_DEPTH: usize = 4;

/// The saves found with a game.
pub struct OwnSaves {
    /// How many saves there are to play.
    pub files: usize,
    /// What an import reads: everything below the game's `Save` folder.
    pub source: Box<dyn GameSource + Send>,
}

impl std::fmt::Debug for OwnSaves {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnSaves")
            .field("files", &self.files)
            .finish_non_exhaustive()
    }
}

/// The files of a game folder's `Save` folder, listed below `Save/` as the importer expects.
struct SaveFolder {
    files: Vec<(PathBuf, SourceEntry)>,
}

impl SaveFolder {
    fn read(root: &Path) -> Self {
        let mut files = Vec::new();
        let mut folders = vec![(root.to_path_buf(), "Save/".to_owned(), 0)];
        while let Some((folder, prefix, depth)) = folders.pop() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() && depth < MAX_DEPTH => {
                        folders.push((entry.path(), format!("{name}/"), depth + 1));
                    }
                    Ok(kind) if kind.is_file() => {
                        let size = entry.metadata().map_or(0, |meta| meta.len());
                        files.push((entry.path(), SourceEntry { path: name, size }));
                    }
                    _ => {}
                }
            }
            if files.len() > MAX_ENTRIES {
                break;
            }
        }
        files.sort_by(|a, b| a.1.path.cmp(&b.1.path));
        Self { files }
    }
}

impl GameSource for SaveFolder {
    fn list(&self) -> Result<Vec<SourceEntry>, String> {
        Ok(self.files.iter().map(|(_, entry)| entry.clone()).collect())
    }

    fn open(&self, index: usize) -> io::Result<Box<dyn Read>> {
        let (path, _) = self
            .files
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such entry"))?;
        Ok(Box::new(File::open(path)?))
    }
}

/// How many of the saves an import of `source` would put below `Save/` can be played: a `.sav`
/// file with something in it, the system's own file apart.
fn playable(source: &dyn GameSource) -> usize {
    let Ok((entries, plan)) = plan_import(source) else {
        return 0;
    };
    plan.copies
        .iter()
        .filter(|(index, destination)| {
            let in_save_folder = entries[*index]
                .path
                .split(['/', '\\'])
                .rev()
                .skip(1)
                .any(|part| part.eq_ignore_ascii_case("Save"));
            let name = destination.rsplit('/').next().unwrap_or_default();
            in_save_folder
                && entries[*index].size > 0
                && is_save_file(name)
                && !name.eq_ignore_ascii_case(SYSTEM_FILE)
        })
        .count()
}

fn source_of(game: &GameDescriptor, names: ArchiveNames<'_>) -> Option<Box<dyn GameSource + Send>> {
    if game.is_installable {
        return None;
    }
    if game.is_archive {
        let file = File::open(&game.source_path).ok()?;
        return Some(Box::new(ZipSource::from_file(file).ok()?));
    }
    let found = locate_game_dir_reading(&game.source_path, names)?;
    let folder = game_folder(&found.data_dir)?;
    let saves = crate::resolve_ignoring_case(folder, "Save")?;
    Some(Box::new(SaveFolder::read(&saves)))
}

/// The saves `game` came with; `None` when it has no `Save` folder with a save to play in it.
pub fn find_own_saves(game: &GameDescriptor, names: ArchiveNames<'_>) -> Option<OwnSaves> {
    let source = source_of(game, names)?;
    let files = playable(&*source);
    (files > 0).then_some(OwnSaves { files, source })
}
