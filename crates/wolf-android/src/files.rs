// crates/wolf-android/src/files.rs
//! Where the game's files live on the device: the `Data` folder
//! sideloaded onto the storage or packed into the APK, and the private folder
//! holding the saves.

use std::path::{Component, Path, PathBuf};
#[cfg(target_os = "android")]
use std::rc::Rc;

use wolf_core::{SaveFileInfo, SaveFiles, StringHost};
pub use wolf_host::DirFiles;
#[cfg(any(target_os = "android", test))]
use wolf_host::GameFiles;

/// Folders probed for a sideloaded game's `Data` folder, after the app's own
/// external files folder. Both need the user to have granted storage access.
pub const SIDELOAD_DIRS: [&str; 2] = ["/sdcard/EasyWolf/Data", "/storage/emulated/0/EasyWolf/Data"];

/// True if `dir` looks like a WOLF `Data` folder: it holds `BasicData` or
/// `MapData`, or the whole folder packed in a `Data.wolf` archive.
pub fn is_data_dir(dir: &Path) -> bool {
    dir.join("BasicData").is_dir()
        || dir.join("MapData").is_dir()
        || dir.join("Data.wolf").is_file()
        || dir.join("data.wolf").is_file()
}

/// The first sideloaded `Data` folder: `Data` inside the app's external files
/// folder (`/sdcard/Android/data/<package>/files`), else [`SIDELOAD_DIRS`].
pub fn find_sideloaded_data(external_files: Option<&Path>) -> Option<PathBuf> {
    external_files
        .map(|dir| dir.join("Data"))
        .into_iter()
        .chain(SIDELOAD_DIRS.iter().map(PathBuf::from))
        .find(|dir| is_data_dir(dir))
}

/// The font files (`*.ttf`, `*.otf`, `*.ttc`) directly inside `dir`, with
/// their bytes, in path order: the fonts a game ships beside its `Data`
/// folder, which Game.exe registers at start.
pub fn font_files_in(dir: &Path) -> Vec<Vec<u8>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|extension| {
                ["ttf", "otf", "ttc"]
                    .iter()
                    .any(|known| extension.eq_ignore_ascii_case(known))
            })
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| std::fs::read(path).ok())
        .collect()
}

/// The folder the game writes to: save files (commands 220..222) and the
/// text files of command 122. Paths are relative to it; a name that is
/// absolute, names a drive (`:`) or steps up (`..`) is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFolder {
    root: PathBuf,
}

impl GameFolder {
    /// The folder at `root`, which saves land inside as `Save/SaveData01.sav`.
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn path(&self, file: &str) -> Option<PathBuf> {
        let relative = PathBuf::from(file.replace('\\', "/"));
        let inside = !file.contains(':')
            && relative
                .components()
                .all(|part| matches!(part, Component::Normal(_)));
        inside.then(|| self.root.join(relative))
    }
}

impl SaveFiles for GameFolder {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(file)?).ok()
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        let Some(path) = self.path(file) else {
            return false;
        };
        path.parent()
            .is_none_or(|dir| std::fs::create_dir_all(dir).is_ok())
            && std::fs::write(path, bytes).is_ok()
    }

    fn list(&self, dir: &str) -> Vec<SaveFileInfo> {
        wolf_host::list_save_folder(&self.root, dir)
    }
}

impl StringHost for GameFolder {
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        SaveFiles::read(self, file)
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        SaveFiles::write(self, file, bytes)
    }
}

/// A `Data` folder packed into the APK, read through the NDK's asset manager.
#[cfg(target_os = "android")]
pub struct ApkFiles {
    manager: ndk::asset::AssetManager,
    /// `"Data"` when the APK keeps the folder's name, else empty.
    prefix: &'static str,
}

#[cfg(target_os = "android")]
impl std::fmt::Debug for ApkFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApkFiles")
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

#[cfg(target_os = "android")]
impl ApkFiles {
    /// The game in the APK's assets: `assets/Data/...`, or the folder's
    /// content at the assets root. `None` when the APK carries no game.
    pub fn open(manager: ndk::asset::AssetManager) -> Option<Self> {
        let mut files = Self {
            manager,
            prefix: "Data",
        };
        if files.has_game() {
            return Some(files);
        }
        files.prefix = "";
        files.has_game().then_some(files)
    }

    fn has_game(&self) -> bool {
        ["BasicData", "MapData"]
            .into_iter()
            .any(|dir| !self.list(dir).is_empty())
            || self
                .list("")
                .iter()
                .any(|name| name.eq_ignore_ascii_case("Data.wolf"))
    }

    /// The assets with each `.wolf` archive among them mounted below the
    /// loose files ([`wolf_host::mount_archives`]).
    pub fn mounted(self) -> Rc<dyn GameFiles> {
        wolf_host::mount_archives(Rc::new(self))
    }

    /// The files in the asset folder `asset_dir`, named as inside `dir`.
    fn list_asset_dir(&self, asset_dir: &str, dir: &str) -> Vec<String> {
        let Ok(name) = std::ffi::CString::new(asset_dir) else {
            return Vec::new();
        };
        self.manager
            .open_dir(&name)
            .into_iter()
            .flatten()
            .map(|file| {
                let file = file.to_string_lossy();
                if dir.is_empty() {
                    file.into_owned()
                } else {
                    format!("{dir}/{file}")
                }
            })
            .collect()
    }

    fn asset_path(&self, path: &str) -> String {
        let path = path.trim_matches('/');
        match (self.prefix.is_empty(), path.is_empty()) {
            (true, _) => path.to_owned(),
            (false, true) => self.prefix.to_owned(),
            (false, false) => format!("{}/{path}", self.prefix),
        }
    }
}

#[cfg(target_os = "android")]
impl GameFiles for ApkFiles {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        use std::io::Read;
        let open = |asset_path: &str| {
            let name = std::ffi::CString::new(asset_path).ok()?;
            self.manager.open(&name)
        };
        // Files bundled beside `Data` (the SoundFont) sit at the assets root.
        let mut asset = open(&self.asset_path(path)).or_else(|| {
            (!self.prefix.is_empty())
                .then(|| open(path.trim_matches('/')))
                .flatten()
        })?;
        let mut bytes = Vec::new();
        asset.read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    /// The files directly inside `dir` (the NDK lists no sub-folders),
    /// sorted. The game's root also lists the files at the assets root
    /// when the APK keeps the `Data` folder's name.
    fn list(&self, dir: &str) -> Vec<String> {
        let dir = dir.trim_matches('/');
        let mut entries = self.list_asset_dir(&self.asset_path(dir), dir);
        if dir.is_empty() && !self.prefix.is_empty() {
            entries.extend(self.list_asset_dir("", ""));
        }
        entries.sort();
        entries.dedup();
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A fresh empty directory under the system temp folder, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "wolf-android-test-{}-{}",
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

    #[test]
    fn files_and_folders_are_found_ignoring_case() {
        let temp = TempDir::new();
        std::fs::create_dir_all(temp.0.join("Systemfile")).unwrap();
        std::fs::write(temp.0.join("Systemfile/Title.PNG"), b"png").unwrap();
        let files = DirFiles::new(&temp.0);
        assert_eq!(files.read("SystemFile/title.png"), Some(b"png".to_vec()));
        assert_eq!(files.list("SystemFile"), ["SystemFile/Title.PNG"]);
        assert_eq!(files.read("SystemFile/other.png"), None);
    }

    #[test]
    fn a_data_folder_has_basic_or_map_data() {
        let temp = TempDir::new();
        assert!(!is_data_dir(&temp.0));
        std::fs::create_dir(temp.0.join("MapData")).unwrap();
        assert!(is_data_dir(&temp.0));
        let other = TempDir::new();
        std::fs::create_dir(other.0.join("BasicData")).unwrap();
        assert!(is_data_dir(&other.0));
    }

    #[test]
    fn a_data_folder_may_hold_only_the_data_archive() {
        let temp = TempDir::new();
        std::fs::write(temp.0.join("SE.wolf"), b"x").unwrap();
        assert!(!is_data_dir(&temp.0), "another archive is not the game");
        std::fs::create_dir(temp.0.join("Data.wolf")).unwrap();
        assert!(!is_data_dir(&temp.0), "a folder is not an archive");
        std::fs::remove_dir(temp.0.join("Data.wolf")).unwrap();
        std::fs::write(temp.0.join("Data.wolf"), b"x").unwrap();
        assert!(is_data_dir(&temp.0));
        let lower = TempDir::new();
        std::fs::write(lower.0.join("data.wolf"), b"x").unwrap();
        assert!(is_data_dir(&lower.0));
    }

    #[test]
    fn a_sideloaded_game_may_be_packed_in_data_wolf() {
        let temp = TempDir::new();
        std::fs::create_dir_all(temp.0.join("Data")).unwrap();
        std::fs::write(temp.0.join("Data/Data.wolf"), b"x").unwrap();
        assert_eq!(
            find_sideloaded_data(Some(&temp.0)),
            Some(temp.0.join("Data"))
        );
    }

    #[test]
    fn the_apps_external_folder_is_searched_first() {
        let temp = TempDir::new();
        assert_eq!(find_sideloaded_data(Some(&temp.0)), None);
        std::fs::create_dir_all(temp.0.join("Data/BasicData")).unwrap();
        assert_eq!(
            find_sideloaded_data(Some(&temp.0)),
            Some(temp.0.join("Data"))
        );
    }

    #[test]
    fn font_files_are_read_in_path_order() {
        let temp = TempDir::new();
        std::fs::write(temp.0.join("b.TTF"), b"b").unwrap();
        std::fs::write(temp.0.join("a.otf"), b"a").unwrap();
        std::fs::write(temp.0.join("c.ttc"), b"c").unwrap();
        std::fs::write(temp.0.join("readme.txt"), b"x").unwrap();
        std::fs::create_dir(temp.0.join("d.ttf")).unwrap();
        assert_eq!(
            font_files_in(&temp.0),
            vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()]
        );
        assert!(font_files_in(&temp.0.join("missing")).is_empty());
    }

    #[test]
    fn dir_files_read_and_list_sorted() {
        let temp = TempDir::new();
        std::fs::create_dir(temp.0.join("MapData")).unwrap();
        std::fs::write(temp.0.join("MapData/B.mps"), b"b").unwrap();
        std::fs::write(temp.0.join("MapData/A.mps"), b"a").unwrap();
        std::fs::write(temp.0.join("Font.ttf"), b"f").unwrap();
        let files = DirFiles::new(&temp.0);
        assert_eq!(files.read("MapData/A.mps"), Some(b"a".to_vec()));
        assert_eq!(files.read("MapData/none.mps"), None);
        assert_eq!(
            files.list("MapData"),
            vec!["MapData/A.mps", "MapData/B.mps"]
        );
        assert_eq!(files.list(""), vec!["Font.ttf", "MapData"]);
        assert!(files.list("CharaChip").is_empty());
    }

    #[test]
    fn saves_are_written_under_the_folder_and_read_back() {
        let temp = TempDir::new();
        let folder = GameFolder::new(temp.0.clone());
        assert_eq!(SaveFiles::read(&folder, "Save/SaveData01.sav"), None);
        assert!(SaveFiles::write(&folder, "Save\\SaveData01.sav", b"slot"));
        assert_eq!(
            std::fs::read(temp.0.join("Save/SaveData01.sav")).unwrap(),
            b"slot"
        );
        assert_eq!(
            SaveFiles::read(&folder, "Save/SaveData01.sav"),
            Some(b"slot".to_vec())
        );
    }

    #[test]
    fn names_outside_the_folder_are_refused() {
        let temp = TempDir::new();
        let folder = GameFolder::new(temp.0.join("game"));
        for name in [
            "../escape.sav",
            "Save/../../escape.sav",
            "..\\escape.sav",
            "/etc/passwd",
            "C:\\Windows\\win.ini",
            "C:evil",
        ] {
            assert!(!SaveFiles::write(&folder, name, b"x"), "{name}");
            assert_eq!(SaveFiles::read(&folder, name), None, "{name}");
            assert!(!folder.write_file(name, b"x"), "{name}");
        }
        assert!(!temp.0.join("escape.sav").exists());
        assert!(!temp.0.join("game").exists());
    }

    #[test]
    fn text_files_share_the_folder() {
        let temp = TempDir::new();
        let folder = GameFolder::new(temp.0.clone());
        assert!(folder.write_file("Data\\note.txt", b"hello"));
        assert_eq!(folder.read_file("Data/note.txt"), Some(b"hello".to_vec()));
    }
}
