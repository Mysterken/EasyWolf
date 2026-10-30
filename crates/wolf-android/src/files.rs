// crates/wolf-android/src/files.rs
//! Where the game's files live on the device: the `Data` folder
//! sideloaded onto the storage or packed into the APK.

use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub use wolf_host::DirFiles;
use wolf_host::GameFiles;

/// Folders probed for a sideloaded game's `Data` folder, after the app's own
/// external files folder. Both need the user to have granted storage access.
pub const SIDELOAD_DIRS: [&str; 2] = ["/sdcard/EasyWolf/Data", "/storage/emulated/0/EasyWolf/Data"];

/// Folders probed for the library of sideloaded games, after the app's own
/// `Games` folder. The two spell one place (`/sdcard` is a link to
/// `/storage/emulated/0`), so only the first that exists is read. Both need
/// the user to have granted storage access.
pub const LIBRARY_DIRS: [&str; 2] = [
    "/sdcard/EasyWolf/Games",
    "/storage/emulated/0/EasyWolf/Games",
];

/// Where a player can leave the key of a game whose creator keyed its
/// archives: the key in hexadecimal, as one line of text. The first that
/// exists is read.
pub const ARCHIVE_KEY_FILES: [&str; 2] = [
    "/sdcard/EasyWolf/game-passphrase.txt",
    "/storage/emulated/0/EasyWolf/game-passphrase.txt",
];

/// The archive key a player left in the first of `candidates` that holds one;
/// a file that is no hexadecimal key is logged and skipped.
pub fn read_archive_key(candidates: &[&str]) -> Option<Vec<u8>> {
    candidates.iter().find_map(|path| {
        let text = std::fs::read_to_string(path).ok()?;
        match wolf_host::parse_game_passphrase(&text) {
            Ok(key) => Some(key),
            Err(why) => {
                log::warn!("ignoring {path}: {why}");
                None
            }
        }
    })
}

/// The folders whose games make up the library: `Games` inside the app's
/// external files folder, then the first of [`LIBRARY_DIRS`] that exists.
pub fn library_dirs(external_files: Option<&Path>) -> Vec<PathBuf> {
    library_dirs_from(external_files, &LIBRARY_DIRS)
}

/// [`library_dirs`] with the shared-storage candidates given.
fn library_dirs_from(external_files: Option<&Path>, shared: &[&str]) -> Vec<PathBuf> {
    external_files
        .map(|dir| dir.join("Games"))
        .filter(|dir| dir.is_dir())
        .into_iter()
        .chain(shared.iter().map(PathBuf::from).find(|dir| dir.is_dir()))
        .collect()
}

/// What the app starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Boot {
    /// The game packed into the APK.
    Bundled,
    /// The single game sideloaded as a `Data` folder ([`find_sideloaded_data`]).
    Legacy(PathBuf),
    /// The library of games, to pick one from.
    Launcher,
}

/// The boot decision: a game bundled in the APK is the app's one game; else
/// the legacy `Data` folder is when the library holds no game; else (several
/// games, one, or none) the launcher lists the library.
pub fn decide_boot(bundled: bool, legacy: Option<PathBuf>, library_games: usize) -> Boot {
    match legacy {
        _ if bundled => Boot::Bundled,
        Some(dir) if library_games == 0 => Boot::Legacy(dir),
        _ => Boot::Launcher,
    }
}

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

/// The assets of an APK as the NDK's asset manager serves them: a name is a UTF-8 C string,
/// whatever the characters in it, and a folder lists the files directly inside it. A trait so
/// that [`AssetFiles`] runs, off a device, over a fake.
pub trait AssetSource {
    /// The bytes of the asset `name`; `None` when there is none.
    fn read_asset(&self, name: &CStr) -> Option<Vec<u8>>;

    /// The names of the files directly inside the asset folder `dir` (no sub-folders, in no
    /// particular order); empty when there is none.
    fn list_assets(&self, dir: &CStr) -> Vec<CString>;
}

#[cfg(target_os = "android")]
impl AssetSource for ndk::asset::AssetManager {
    fn read_asset(&self, name: &CStr) -> Option<Vec<u8>> {
        use std::io::Read;
        let mut bytes = Vec::new();
        self.open(name)?.read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }

    fn list_assets(&self, dir: &CStr) -> Vec<CString> {
        self.open_dir(dir).into_iter().flatten().collect()
    }
}

/// A `Data` folder packed into the APK, read through the NDK's asset manager.
#[cfg(target_os = "android")]
pub type ApkFiles = AssetFiles<ndk::asset::AssetManager>;

/// A `Data` folder packed into the assets of an APK, read through an [`AssetSource`].
pub struct AssetFiles<S> {
    source: S,
    /// `"Data"` when the APK keeps the folder's name, else empty.
    prefix: &'static str,
}

impl<S> std::fmt::Debug for AssetFiles<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssetFiles")
            .field("prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

impl<S: AssetSource + 'static> AssetFiles<S> {
    /// The game in the APK's assets: `assets/Data/...`, or the folder's
    /// content at the assets root. `None` when the APK carries no game.
    pub fn open(source: S) -> Option<Self> {
        let mut files = Self {
            source,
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
    /// loose files ([`wolf_host::mount_archives_with`]).
    pub fn mounted(self, registry: &wolf_host::ContainerRegistry) -> Rc<dyn GameFiles> {
        wolf_host::mount_archives_with(Rc::new(self), registry)
    }

    /// The files in the asset folder `asset_dir`, named as inside `dir`.
    fn list_asset_dir(&self, asset_dir: &str, dir: &str) -> Vec<String> {
        let Ok(name) = CString::new(asset_dir) else {
            return Vec::new();
        };
        self.source
            .list_assets(&name)
            .into_iter()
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

impl<S: AssetSource + 'static> GameFiles for AssetFiles<S> {
    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let open = |asset_path: &str| {
            let name = CString::new(asset_path).ok()?;
            self.source.read_asset(&name)
        };
        // Files bundled beside `Data` (the SoundFont) sit at the assets root.
        open(&self.asset_path(path)).or_else(|| {
            (!self.prefix.is_empty())
                .then(|| open(path.trim_matches('/')))
                .flatten()
        })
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
    fn the_archive_key_is_read_from_the_first_file_that_holds_one() {
        let dir = std::env::temp_dir().join(format!("easywolf-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.txt");
        let good = dir.join("good.txt");
        std::fs::write(&bad, "not hexadecimal").unwrap();
        std::fs::write(&good, "4A 6f\n").unwrap();
        let (bad, good) = (bad.to_str().unwrap(), good.to_str().unwrap());
        let missing = "/nonexistent/game-passphrase.txt";
        assert_eq!(
            read_archive_key(&[missing, bad, good]),
            Some(vec![0x4A, 0x6F])
        );
        assert_eq!(read_archive_key(&[missing, bad]), None);
        assert_eq!(read_archive_key(&[]), None);
        let _ = std::fs::remove_dir_all(&dir);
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
    fn the_library_is_the_app_folder_then_the_first_shared_one() {
        let temp = TempDir::new();
        let (first, second) = (temp.0.join("first"), temp.0.join("second"));
        let shared = [first.to_str().unwrap(), second.to_str().unwrap()];
        assert!(library_dirs_from(Some(&temp.0), &shared).is_empty());
        std::fs::create_dir(temp.0.join("Games")).unwrap();
        assert_eq!(
            library_dirs_from(Some(&temp.0), &shared),
            vec![temp.0.join("Games")]
        );
        // `/sdcard` and `/storage/emulated/0` are one place: read once.
        std::fs::create_dir(&second).unwrap();
        std::fs::create_dir(&first).unwrap();
        assert_eq!(
            library_dirs_from(Some(&temp.0), &shared),
            vec![temp.0.join("Games"), first.clone()]
        );
        assert_eq!(library_dirs_from(None, &shared).len(), 1);
    }

    #[test]
    fn the_boot_decision_follows_the_games_present() {
        let legacy = || Some(PathBuf::from("/sdcard/EasyWolf/Data"));
        // A bundled game is the app, whatever else is on the device.
        assert_eq!(decide_boot(true, legacy(), 3), Boot::Bundled);
        assert_eq!(decide_boot(true, None, 0), Boot::Bundled);
        // The legacy folder boots directly only when the library is empty.
        assert_eq!(
            decide_boot(false, legacy(), 0),
            Boot::Legacy(PathBuf::from("/sdcard/EasyWolf/Data"))
        );
        assert_eq!(decide_boot(false, legacy(), 1), Boot::Launcher);
        // One, several or no games in the library: the launcher.
        assert_eq!(decide_boot(false, None, 0), Boot::Launcher);
        assert_eq!(decide_boot(false, None, 1), Boot::Launcher);
        assert_eq!(decide_boot(false, None, 7), Boot::Launcher);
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

    /// An asset store with the files at the paths it is given (full asset paths), which lists the
    /// files directly inside a folder as the NDK does. Names are compared as the UTF-8 bytes
    /// the C strings carry.
    struct FakeAssets(Vec<(&'static str, &'static [u8])>);

    impl AssetSource for FakeAssets {
        fn read_asset(&self, name: &CStr) -> Option<Vec<u8>> {
            let name = name.to_bytes();
            self.0
                .iter()
                .find(|(path, _)| path.as_bytes() == name)
                .map(|(_, bytes)| bytes.to_vec())
        }

        fn list_assets(&self, dir: &CStr) -> Vec<CString> {
            let dir = dir.to_str().unwrap();
            self.0
                .iter()
                .filter_map(|(path, _)| {
                    let rest = if dir.is_empty() {
                        path
                    } else {
                        path.strip_prefix(dir)?.strip_prefix('/')?
                    };
                    (!rest.contains('/')).then(|| CString::new(rest).unwrap())
                })
                .collect()
        }
    }

    #[test]
    fn assets_with_non_ascii_names_are_listed_and_opened() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("Data/BasicData/Game.dat", b"game"),
            ("Data/BGM/\u{66f2}.ogg", b"ogg"),
            ("Data/BGM/a.ogg", b"a"),
            ("Data/Misc/\u{8aac}\u{660e} [1].dat", b"doc"),
        ]))
        .expect("a game");
        assert_eq!(files.list("BGM"), vec!["BGM/a.ogg", "BGM/\u{66f2}.ogg"]);
        assert_eq!(files.list("Misc"), vec!["Misc/\u{8aac}\u{660e} [1].dat"]);
        assert_eq!(files.read("BGM/\u{66f2}.ogg"), Some(b"ogg".to_vec()));
        assert_eq!(
            files.read("Misc/\u{8aac}\u{660e} [1].dat"),
            Some(b"doc".to_vec())
        );
        assert_eq!(files.read("BGM/\u{4ed6}.ogg"), None);
    }

    #[test]
    fn a_game_at_the_assets_root_keeps_its_non_ascii_names_too() {
        let files = AssetFiles::open(FakeAssets(vec![
            ("MapData/Map001.mps", b"map"),
            ("Pic/\u{7d75}.png", b"png"),
        ]))
        .expect("a game");
        assert_eq!(files.list("Pic"), vec!["Pic/\u{7d75}.png"]);
        assert_eq!(files.read("/Pic/\u{7d75}.png"), Some(b"png".to_vec()));
    }
}
