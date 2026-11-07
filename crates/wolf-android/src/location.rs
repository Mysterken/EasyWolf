// crates/wolf-android/src/location.rs
//! Where the library of games lives, decided in one place. [`LibraryLocation`] answers, each time
//! it is asked (a scan, an import, a start), which folders hold games, where the media scanner's
//! marker goes, where else a SoundFont is looked for, and how to say all that to the player. The
//! answer is never cached, so a change of permission takes effect without a restart.
//!
//! [`AppFolders`] is the restricted build's rule: the games are in the app's own folder, which
//! needs no permission. [`SharedFolder`] (the `all-files` feature, the "storage" build) keeps
//! them in a public folder, `<external storage>/EasyWolf/Games`, that the player fills and patches
//! by hand with any file manager, but only while All files access is granted and the device has
//! it at all (Android 11 or newer); otherwise it answers as [`AppFolders`]. Granting never moves
//! or deletes anything, and revoking only hides the shared games again.

use std::path::{Path, PathBuf};

/// The folder of the shared library, below the external storage: `<external storage>/EasyWolf`.
pub const SHARED_DIR_NAME: &str = "EasyWolf";
/// The folder inside a library root that holds the games.
const GAMES_DIR: &str = "Games";

/// What the Settings screen says of the shared folder.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SharedFolderState {
    /// This build has no shared folder (the restricted build): nothing about it is shown.
    #[default]
    Hidden,
    /// The device is older than Android 11, which has no All files access.
    NeedsAndroid11,
    /// The system gave no external storage folder: there is no shared folder to use.
    Unavailable,
    /// All files access is not granted; the games are in the app's folder. The folder they would
    /// be kept in if it were (`.../EasyWolf/Games`).
    Off(PathBuf),
    /// All files access is granted: the games are kept in this folder (`.../EasyWolf/Games`).
    On(PathBuf),
}

/// Where the library lives.
pub trait LibraryLocation {
    /// The folders that hold games, the first one taking the games that are added.
    fn game_dirs(&self) -> Vec<PathBuf>;

    /// The folder the media scanner's `.nomedia` marker goes in: the one holding the games'
    /// folder, so that the marker covers it and the folders beside it.
    fn media_marker_root(&self) -> Option<PathBuf>;

    /// Folders searched for a SoundFont, in order, besides the game's own files and before the
    /// app's own SoundFont: the one named `soundfont.sf2` in a folder, else its first `.sf2` by
    /// name (as a game's own folder is searched).
    fn soundfont_dirs(&self) -> Vec<PathBuf>;

    /// One line that says where the games are, for the player.
    fn describe(&self) -> String;

    /// Makes the folders the library needs and the marker in them. Done at start-up and when the
    /// answer changes; nothing is moved or deleted. A failure is logged and the app goes on.
    fn prepare(&self) {}

    /// What the Settings screen says of the shared folder.
    fn shared_folder(&self) -> SharedFolderState {
        SharedFolderState::Hidden
    }

    /// Keeps the games in `dir`, a folder the player chose, instead of the shared folder's own
    /// `Games` (`None` goes back to it). Returns whether this location can: only one with a shared
    /// folder can, and the folder is in use only while the shared folder is. The default cannot.
    fn set_custom_games_dir(&mut self, _dir: Option<PathBuf>) -> bool {
        false
    }

    /// Whether the player can choose the folder of the games: the shared folder is in use.
    fn can_choose_games_dir(&self) -> bool {
        false
    }
}

/// The folder a document tree address names, as a path on the device's storage: the address the
/// system's folder picker answers with (`content://com.android.externalstorage.documents/tree/
/// primary%3AGames%2FWolf`) is `<external storage>/Games/Wolf`, and one of a card
/// (`1234-ABCD%3AGames`) is `/storage/1234-ABCD/Games`. `None` for a folder of any other
/// provider (Downloads, a cloud drive), for the root of a volume (a games folder is a folder of
/// it, not the whole storage) and for a path that climbs out of its volume.
pub fn tree_uri_to_path(uri: &str, external_storage: &str) -> Option<PathBuf> {
    const PREFIX: &str = "content://com.android.externalstorage.documents/tree/";
    let id = percent_decode(uri.trim().strip_prefix(PREFIX)?)?;
    let (volume, relative) = id.split_once(':')?;
    let mut path = if volume == "primary" {
        let storage = Path::new(external_storage.trim());
        storage.is_absolute().then(|| storage.to_path_buf())?
    } else if !volume.is_empty()
        && volume
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        Path::new("/storage").join(volume)
    } else {
        return None;
    };
    let mut folders = 0;
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        if part == "." || part == ".." || part.chars().any(char::is_control) {
            return None;
        }
        path.push(part);
        folders += 1;
    }
    (folders > 0).then_some(path)
}

/// `text` with its `%XX` escapes read as UTF-8; `None` for a bad escape or bytes that are no text.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The shared library folder for the external storage at `external_storage`: `EasyWolf` inside
/// it. `None` for an empty or relative answer, which is no folder to use.
pub fn shared_root_in(external_storage: &str) -> Option<PathBuf> {
    let path = Path::new(external_storage.trim());
    (path.is_absolute()).then(|| path.join(SHARED_DIR_NAME))
}

/// The restricted build's rule, and the shared build's while its permission is off: the games are
/// in `Games` below the app's files folder ([`crate::files::library_root`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppFolders {
    root: Option<PathBuf>,
}

impl AppFolders {
    /// The app folders below `root`; `None` when the system gives no folder at all.
    pub fn new(root: Option<PathBuf>) -> Self {
        Self { root }
    }

    /// The app folders for the external and the internal files folder the system gave
    /// ([`crate::files::library_root`] chooses between them).
    pub fn from_dirs(external_files: Option<&Path>, internal_files: Option<&Path>) -> Self {
        Self::new(crate::files::library_root(external_files, internal_files).map(Path::to_path_buf))
    }
}

impl LibraryLocation for AppFolders {
    fn game_dirs(&self) -> Vec<PathBuf> {
        self.root.iter().map(|root| root.join(GAMES_DIR)).collect()
    }

    fn media_marker_root(&self) -> Option<PathBuf> {
        self.root.clone()
    }

    fn soundfont_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn describe(&self) -> String {
        "App folder".to_owned()
    }
}

#[cfg(feature = "all-files")]
pub use shared::{AccessProvider, SharedFolder};

#[cfg(feature = "all-files")]
mod shared {
    use std::path::{Path, PathBuf};

    use super::{AppFolders, GAMES_DIR, LibraryLocation, SharedFolderState};
    use crate::all_files::{AllFilesAccess, MIN_SDK};

    /// The folder inside the shared root that may hold any number of `SoundFont` files.
    const SOUNDFONTS_DIR: &str = "Soundfonts";

    /// What the system says about All files access, asked each time: the permission can be
    /// switched in the system's settings while the app is running.
    pub trait AccessProvider {
        /// The device's API level.
        fn sdk_int(&self) -> i32;

        /// Whether the app may manage all files now.
        fn access(&self) -> AllFilesAccess;
    }

    /// The storage build's rule: the public folder `<shared root>/Games` while All files access
    /// is granted, with the app's own folders still listed after it; the app folders alone
    /// otherwise.
    pub struct SharedFolder {
        app: AppFolders,
        /// `<external storage>/EasyWolf`; `None` when the system gave no external storage.
        shared_root: Option<PathBuf>,
        access: Box<dyn AccessProvider>,
        /// The folder the player chose for the games, in place of `<shared root>/Games`.
        custom: Option<PathBuf>,
    }

    impl SharedFolder {
        pub fn new(
            app: AppFolders,
            shared_root: Option<PathBuf>,
            access: Box<dyn AccessProvider>,
        ) -> Self {
            Self {
                app,
                shared_root,
                access,
                custom: None,
            }
        }

        /// The folder of the games while the shared folder is in use: the player's choice, else
        /// `Games` in the shared root.
        fn games_dir(&self) -> Option<PathBuf> {
            let root = self.active_root()?;
            Some(self.custom.clone().unwrap_or_else(|| root.join(GAMES_DIR)))
        }

        /// The shared root while the shared folder is in use.
        fn active_root(&self) -> Option<&Path> {
            match self.state() {
                SharedFolderState::On(_) => self.shared_root.as_deref(),
                _ => None,
            }
        }

        /// What the system says now.
        fn state(&self) -> SharedFolderState {
            if self.access.sdk_int() < MIN_SDK {
                return SharedFolderState::NeedsAndroid11;
            }
            let Some(root) = self.shared_root.as_deref() else {
                return SharedFolderState::Unavailable;
            };
            match self.access.access() {
                AllFilesAccess::Granted => SharedFolderState::On(
                    self.custom.clone().unwrap_or_else(|| root.join(GAMES_DIR)),
                ),
                AllFilesAccess::NotGranted => SharedFolderState::Off(root.join(GAMES_DIR)),
            }
        }
    }

    impl LibraryLocation for SharedFolder {
        fn game_dirs(&self) -> Vec<PathBuf> {
            let mut dirs: Vec<PathBuf> = self.games_dir().into_iter().collect();
            dirs.extend(self.app.game_dirs());
            dirs
        }

        fn media_marker_root(&self) -> Option<PathBuf> {
            // A folder the player chose is theirs, and may hold more than games: no marker hides
            // its pictures from the gallery.
            if self.custom.is_some() {
                return self.app.media_marker_root();
            }
            self.active_root()
                .map(Path::to_path_buf)
                .or_else(|| self.app.media_marker_root())
        }

        fn set_custom_games_dir(&mut self, dir: Option<PathBuf>) -> bool {
            self.custom = dir;
            true
        }

        fn can_choose_games_dir(&self) -> bool {
            self.active_root().is_some()
        }

        fn soundfont_dirs(&self) -> Vec<PathBuf> {
            let mut dirs = Vec::new();
            if let Some(root) = self.active_root() {
                dirs.push(root.join(SOUNDFONTS_DIR));
                dirs.push(root.to_path_buf());
            }
            dirs.extend(self.app.soundfont_dirs());
            dirs
        }

        fn describe(&self) -> String {
            match self.shared_folder() {
                SharedFolderState::On(games) => format!("Shared folder: {}", games.display()),
                SharedFolderState::Off(_) => "Shared folder (access off)".to_owned(),
                SharedFolderState::NeedsAndroid11 => {
                    "Shared folder (needs Android 11 or newer)".to_owned()
                }
                // No external storage (and a state this build never has).
                _ => "Shared folder (not available)".to_owned(),
            }
        }

        fn prepare(&self) {
            let Some(root) = self.active_root() else {
                return;
            };
            let games = self.games_dir().unwrap_or_else(|| root.join(GAMES_DIR));
            if let Err(e) = std::fs::create_dir_all(&games) {
                log::error!("cannot create {}: {e}", games.display());
                return;
            }
            if self.custom.is_none() {
                crate::files::hide_from_media_scanner(Some(root));
            }
        }

        fn shared_folder(&self) -> SharedFolderState {
            self.state()
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// An access the test flips, and an API level it fixes.
    #[cfg(feature = "all-files")]
    pub struct FakeAccess {
        pub sdk: i32,
        pub granted: std::rc::Rc<std::cell::Cell<bool>>,
    }

    #[cfg(feature = "all-files")]
    impl AccessProvider for FakeAccess {
        fn sdk_int(&self) -> i32 {
            self.sdk
        }

        fn access(&self) -> crate::all_files::AllFilesAccess {
            crate::all_files::AllFilesAccess::from_flag(self.granted.get())
        }
    }

    /// A location with the folders it is given, for the tests that need two game folders or none.
    pub struct FixedDirs(pub Vec<PathBuf>);

    impl LibraryLocation for FixedDirs {
        fn game_dirs(&self) -> Vec<PathBuf> {
            self.0.clone()
        }

        fn media_marker_root(&self) -> Option<PathBuf> {
            self.0
                .first()
                .and_then(|dir| dir.parent())
                .map(Path::to_path_buf)
        }

        fn soundfont_dirs(&self) -> Vec<PathBuf> {
            Vec::new()
        }

        fn describe(&self) -> String {
            "Fixed folders".to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn app_folders_keep_games_below_the_external_folder_and_the_marker_above_them() {
        let location =
            AppFolders::from_dirs(Some(Path::new("/ext/files")), Some(Path::new("/int/files")));
        assert_eq!(
            location.game_dirs(),
            vec![PathBuf::from("/ext/files/Games")]
        );
        assert_eq!(
            location.media_marker_root(),
            Some(PathBuf::from("/ext/files"))
        );
        assert_eq!(location.soundfont_dirs(), Vec::<PathBuf>::new());
        assert_eq!(location.describe(), "App folder");
        assert_eq!(location.shared_folder(), SharedFolderState::Hidden);
    }

    #[test]
    fn app_folders_fall_back_to_the_internal_folder_and_to_nothing() {
        let internal = AppFolders::from_dirs(None, Some(Path::new("/int/files")));
        assert_eq!(
            internal.game_dirs(),
            vec![PathBuf::from("/int/files/Games")]
        );
        assert_eq!(
            internal.media_marker_root(),
            Some(PathBuf::from("/int/files"))
        );
        let none = AppFolders::from_dirs(None, None);
        assert_eq!(none.game_dirs(), Vec::<PathBuf>::new());
        assert_eq!(none.media_marker_root(), None);
    }

    #[test]
    fn the_app_folders_are_what_the_old_code_chose() {
        for (external, internal) in [
            (Some(Path::new("/e")), Some(Path::new("/i"))),
            (None, Some(Path::new("/i"))),
            (Some(Path::new("/e")), None),
            (None, None),
        ] {
            let location = AppFolders::from_dirs(external, internal);
            assert_eq!(
                location.game_dirs(),
                crate::files::library_dirs(external, internal)
            );
            assert_eq!(
                location.media_marker_root().as_deref(),
                crate::files::library_root(external, internal)
            );
        }
    }

    #[test]
    fn the_shared_root_is_easywolf_in_the_external_storage_the_system_names() {
        assert_eq!(
            shared_root_in("/storage/emulated/0"),
            Some(PathBuf::from("/storage/emulated/0/EasyWolf"))
        );
        assert_eq!(
            shared_root_in(" /storage/1234-ABCD \n"),
            Some(PathBuf::from("/storage/1234-ABCD/EasyWolf"))
        );
        assert_eq!(shared_root_in(""), None);
        assert_eq!(shared_root_in("sdcard"), None);
    }

    #[test]
    fn a_picked_folder_is_a_path_on_the_storage_it_names() {
        const BASE: &str = "content://com.android.externalstorage.documents/tree/";
        let external = "/storage/emulated/0";
        for (id, path) in [
            ("primary%3AGames", "/storage/emulated/0/Games"),
            (
                "primary%3AGames%2FWolf%20RPG",
                "/storage/emulated/0/Games/Wolf RPG",
            ),
            ("primary%3AGames/Wolf", "/storage/emulated/0/Games/Wolf"),
            ("1234-ABCD%3AGames", "/storage/1234-ABCD/Games"),
            (
                "primary%3A%E3%82%B2%E3%83%BC%E3%83%A0",
                "/storage/emulated/0/ゲーム",
            ),
        ] {
            assert_eq!(
                tree_uri_to_path(&format!("{BASE}{id}"), external),
                Some(PathBuf::from(path)),
                "{id}"
            );
        }
    }

    #[test]
    fn a_picked_folder_that_is_no_folder_of_the_storage_is_refused() {
        const BASE: &str = "content://com.android.externalstorage.documents/tree/";
        let external = "/storage/emulated/0";
        for uri in [
            // The whole of a volume is no games folder.
            format!("{BASE}primary%3A"),
            format!("{BASE}1234-ABCD%3A"),
            // Climbing out of the volume.
            format!("{BASE}primary%3A..%2F..%2Fdata"),
            format!("{BASE}primary%3AGames%2F..%2F.."),
            format!("{BASE}primary%3A%2E%2E"),
            // Other providers and shapes.
            "content://com.android.providers.downloads.documents/tree/downloads".to_owned(),
            "content://com.google.android.apps.docs.storage/tree/abc".to_owned(),
            format!("{BASE}no-colon"),
            format!("{BASE}%3AGames"),
            format!("{BASE}bad%2volume%3AGames"),
            format!("{BASE}we%3Aird%3AGames%0Aevil"),
            format!("{BASE}%FF%FE"),
            "/storage/emulated/0/Games".to_owned(),
            String::new(),
        ] {
            assert_eq!(tree_uri_to_path(&uri, external), None, "{uri}");
        }
        // Without an absolute external storage, the primary volume has no place.
        assert_eq!(
            tree_uri_to_path(&format!("{BASE}primary%3AGames"), ""),
            None
        );
        assert_eq!(
            tree_uri_to_path(&format!("{BASE}primary%3AGames"), "sdcard"),
            None
        );
    }

    #[cfg(feature = "all-files")]
    mod shared {
        use super::*;
        use pretty_assertions::assert_eq;
        use std::cell::Cell;
        use std::rc::Rc;

        use super::test_support::FakeAccess;

        fn shared(sdk: i32, granted: bool, root: Option<&str>) -> (SharedFolder, Rc<Cell<bool>>) {
            let flag = Rc::new(Cell::new(granted));
            let location = SharedFolder::new(
                AppFolders::new(Some(PathBuf::from("/ext/files"))),
                root.map(PathBuf::from),
                Box::new(FakeAccess {
                    sdk,
                    granted: flag.clone(),
                }),
            );
            (location, flag)
        }

        #[test]
        fn without_access_or_on_android_10_or_without_a_root_it_answers_as_the_app_folders() {
            let app = AppFolders::new(Some(PathBuf::from("/ext/files")));
            for (sdk, granted, root, why) in [
                (
                    34,
                    false,
                    Some("/sd/EasyWolf"),
                    "Shared folder (access off)",
                ),
                (
                    29,
                    true,
                    Some("/sd/EasyWolf"),
                    "Shared folder (needs Android 11 or newer)",
                ),
                (34, true, None, "Shared folder (not available)"),
            ] {
                let (location, _) = shared(sdk, granted, root);
                assert_eq!(location.game_dirs(), app.game_dirs(), "{why}");
                assert_eq!(location.media_marker_root(), app.media_marker_root());
                assert_eq!(location.soundfont_dirs(), app.soundfont_dirs());
                assert_eq!(location.describe(), why);
            }
        }

        #[test]
        fn its_state_names_the_reason() {
            assert_eq!(
                shared(34, false, Some("/sd/EasyWolf")).0.shared_folder(),
                SharedFolderState::Off(PathBuf::from("/sd/EasyWolf/Games"))
            );
            assert_eq!(
                shared(29, true, Some("/sd/EasyWolf")).0.shared_folder(),
                SharedFolderState::NeedsAndroid11
            );
            assert_eq!(
                shared(30, true, None).0.shared_folder(),
                SharedFolderState::Unavailable
            );
            assert_eq!(
                shared(30, true, Some("/sd/EasyWolf")).0.shared_folder(),
                SharedFolderState::On(PathBuf::from("/sd/EasyWolf/Games"))
            );
        }

        #[test]
        fn with_access_the_shared_folder_comes_first_and_the_app_folder_stays() {
            let (location, _) = shared(34, true, Some("/sd/EasyWolf"));
            assert_eq!(
                location.game_dirs(),
                vec![
                    PathBuf::from("/sd/EasyWolf/Games"),
                    PathBuf::from("/ext/files/Games")
                ]
            );
            assert_eq!(
                location.media_marker_root(),
                Some(PathBuf::from("/sd/EasyWolf"))
            );
            assert_eq!(
                location.soundfont_dirs(),
                vec![
                    PathBuf::from("/sd/EasyWolf/Soundfonts"),
                    PathBuf::from("/sd/EasyWolf")
                ]
            );
            assert_eq!(location.describe(), "Shared folder: /sd/EasyWolf/Games");
        }

        #[test]
        fn the_answer_follows_the_permission_without_a_restart() {
            let (location, granted) = shared(34, false, Some("/sd/EasyWolf"));
            assert_eq!(location.game_dirs().len(), 1);
            granted.set(true);
            assert_eq!(location.game_dirs().len(), 2);
            granted.set(false);
            assert_eq!(location.game_dirs().len(), 1);
        }

        #[test]
        fn a_chosen_folder_takes_the_place_of_the_shared_games_folder_while_access_lasts() {
            let (mut location, granted) = shared(34, true, Some("/sd/EasyWolf"));
            assert!(location.can_choose_games_dir());
            assert!(location.set_custom_games_dir(Some(PathBuf::from("/sd/Games/Wolf"))));
            assert_eq!(
                location.game_dirs(),
                vec![
                    PathBuf::from("/sd/Games/Wolf"),
                    PathBuf::from("/ext/files/Games")
                ]
            );
            assert_eq!(
                location.shared_folder(),
                SharedFolderState::On(PathBuf::from("/sd/Games/Wolf"))
            );
            assert_eq!(location.describe(), "Shared folder: /sd/Games/Wolf");
            // The folder is the player's: the gallery's marker goes to the app's folder only.
            assert_eq!(
                location.media_marker_root(),
                Some(PathBuf::from("/ext/files"))
            );
            // Without access the app's folder is all there is, and no choice can be made.
            granted.set(false);
            assert!(!location.can_choose_games_dir());
            assert_eq!(
                location.game_dirs(),
                vec![PathBuf::from("/ext/files/Games")]
            );
            // The choice is still held for when access is back, and `None` gives the default.
            granted.set(true);
            assert_eq!(location.game_dirs()[0], PathBuf::from("/sd/Games/Wolf"));
            assert!(location.set_custom_games_dir(None));
            assert_eq!(location.game_dirs()[0], PathBuf::from("/sd/EasyWolf/Games"));
            assert_eq!(
                location.media_marker_root(),
                Some(PathBuf::from("/sd/EasyWolf"))
            );
        }

        #[test]
        fn a_chosen_folder_is_made_but_gets_no_marker() {
            let temp = std::env::temp_dir().join(format!(
                "wolf-android-location-custom-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&temp);
            std::fs::create_dir_all(&temp).unwrap();
            let mut location = SharedFolder::new(
                AppFolders::new(Some(temp.join("app"))),
                Some(temp.join("sd/EasyWolf")),
                Box::new(FakeAccess {
                    sdk: 34,
                    granted: Rc::new(Cell::new(true)),
                }),
            );
            let chosen = temp.join("sd/Pictures/Games");
            // The default folder exists already: a marker would be written in it if one were.
            std::fs::create_dir_all(temp.join("sd/EasyWolf")).unwrap();
            location.set_custom_games_dir(Some(chosen.clone()));
            location.prepare();
            assert!(chosen.is_dir());
            assert!(!chosen.join(".nomedia").exists());
            assert!(!temp.join("sd/Pictures/.nomedia").exists());
            assert!(
                !temp.join("sd/EasyWolf/.nomedia").exists(),
                "the default folder is left alone"
            );
            assert!(!temp.join("sd/EasyWolf/Games").exists());
            let _ = std::fs::remove_dir_all(&temp);
        }

        #[test]
        fn the_app_folders_alone_cannot_have_a_chosen_folder() {
            let mut app = AppFolders::new(Some(PathBuf::from("/ext/files")));
            assert!(!app.can_choose_games_dir());
            assert!(!app.set_custom_games_dir(Some(PathBuf::from("/sd/Games"))));
            assert_eq!(app.game_dirs(), vec![PathBuf::from("/ext/files/Games")]);
        }

        #[test]
        fn granting_makes_the_games_folder_and_the_marker_and_revoking_leaves_them() {
            let temp =
                std::env::temp_dir().join(format!("wolf-android-location-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&temp);
            std::fs::create_dir_all(&temp).unwrap();
            let root = temp.join("sd/EasyWolf");
            let flag = Rc::new(Cell::new(false));
            let location = SharedFolder::new(
                AppFolders::new(Some(temp.join("app"))),
                Some(root.clone()),
                Box::new(FakeAccess {
                    sdk: 34,
                    granted: flag.clone(),
                }),
            );
            location.prepare();
            assert!(!root.exists(), "nothing is made without access");
            flag.set(true);
            location.prepare();
            assert!(root.join("Games").is_dir());
            assert!(root.join(".nomedia").is_file());
            std::fs::write(root.join("Games/keep.txt"), b"x").unwrap();
            flag.set(false);
            location.prepare();
            assert!(root.join("Games/keep.txt").is_file());
            assert!(root.join(".nomedia").is_file());
            let _ = std::fs::remove_dir_all(&temp);
        }
    }
}
