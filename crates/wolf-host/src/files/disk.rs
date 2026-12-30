//! A game folder on disk: where a running game reads and writes its files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::*;
use crate::save_history::{Recorder, SaveHistory};

/// A filesystem-backed game folder: save files (commands 220..222) and the
/// text files of command 122, both under one root (the game folder, the parent
/// of `Data`). A name that is absolute, names a drive (`:`) or steps up (`..`)
/// is refused. A `Data/...` file missing on disk is read from the game's
/// files when [`Self::with_data`] gave them (the version files packed in
/// `Data/*.wolf` archives).
#[derive(Debug, Clone)]
pub struct DiskGameFolder {
    root: PathBuf,
    data: Option<Arc<dyn GameFiles>>,
    /// Keeps an earlier copy of each save that is written over.
    history: Option<Arc<Recorder>>,
}

/// Equal when both read the same root and the same files.
impl PartialEq for DiskGameFolder {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && match (&self.data, &other.data) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Eq for DiskGameFolder {}

impl DiskGameFolder {
    /// The folder at `root`, which saves land inside as `Save/SaveData01.sav`.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_data(root, None)
    }

    /// The folder at `root` whose `Data/...` files, when not on disk, come
    /// from `data`.
    pub fn with_data(root: impl Into<PathBuf>, data: Option<Arc<dyn GameFiles>>) -> Self {
        Self {
            root: root.into(),
            data,
            history: None,
        }
    }

    /// The folder the game reads and writes below.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Keeps the earlier copies of the saves written here in `history`: what a player's game
    /// does, and a tool that only runs a game does not.
    #[must_use]
    pub fn keeping_history(mut self, history: SaveHistory) -> Self {
        self.history = Some(Arc::new(Recorder::new(history)));
        self
    }

    fn path(&self, file: &str) -> Option<PathBuf> {
        let relative = PathBuf::from(file.replace('\\', "/"));
        let inside = !file.contains(':')
            && !is_rooted_path(file)
            && relative
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)));
        inside.then(|| self.root.join(relative))
    }

    /// Where `file` is, or would be written: each part that exists under another
    /// case keeps the spelling on disk ([`resolve_ignoring_case`]).
    fn resolved_path(&self, file: &str) -> Option<PathBuf> {
        let exact = self.path(file)?;
        if exact.exists() {
            return Some(exact);
        }
        let mut found = self.root.clone();
        for name in file.split(['/', '\\']).filter(|part| !part.is_empty()) {
            found = resolve_ignoring_case(&found, name).unwrap_or_else(|| found.join(name));
        }
        Some(found)
    }
}

impl wolf_core::SaveFiles for DiskGameFolder {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.resolved_path(file)?).ok()
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        if is_forbidden_write_path(file) {
            return false;
        }
        let Some(path) = self.resolved_path(file) else {
            return false;
        };
        // The name as the disk spells it, from the game folder down.
        let name = path.strip_prefix(&self.root).ok().map_or_else(
            || file.to_owned(),
            |name| name.to_string_lossy().replace('\\', "/"),
        );
        let earlier = self
            .history
            .as_ref()
            .and_then(|history| history.before_write(&name, &path, bytes));
        let written = path
            .parent()
            .is_none_or(|dir| std::fs::create_dir_all(dir).is_ok())
            && write_save(&path, bytes).is_ok();
        // After the save, so that the copy takes no room and no time from it.
        if let Some((history, earlier)) = self.history.as_ref().zip(earlier) {
            history.record(earlier);
        }
        written
    }

    fn list(&self, dir: &str) -> Vec<wolf_core::save::SaveFileInfo> {
        list_save_folder(&self.root, dir)
    }
}

impl wolf_core::StringHost for DiskGameFolder {
    /// The file on disk (a loose file wins), else a `Data/...` file of the
    /// game's files.
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        <Self as wolf_core::SaveFiles>::read(self, file)
            .or_else(|| self.data.as_ref()?.read(&data_rest(file)?))
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        <Self as wolf_core::SaveFiles>::write(self, file, bytes)
    }

    fn game_title(&self) -> Option<(String, String)> {
        crate::assets::game_titles(self.data.as_deref()?)
    }

    fn sound_duration_ms(&self, file: &str) -> Option<u64> {
        crate::audio_length::duration_ms(&self.read_file(file)?)
    }

    /// The entry names of the folder (minus `.` and `..`), sorted; `None` when it is no folder
    /// inside the game folder.
    fn list_folder(&self, folder: &str) -> Option<Vec<String>> {
        let mut names: Vec<String> = std::fs::read_dir(self.path(folder)?)
            .ok()?
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "." && name != ".." && !is_temporary_name(name))
            .collect();
        names.sort();
        Some(names)
    }
}
