//! Where the library of games lives, decided in one place. [`LibraryLocation`] answers, each time
//! it is asked (a scan, an import, a start), which folders hold games, where the media scanner's
//! marker goes, where else a SoundFont is looked for, and how to say all that to the player. The
//! answer is never cached, so a change of permission takes effect without a restart.
//!
//! [`AppFolders`] is the plain rule: the games are in `Games` below one folder. The desktop uses it
//! as it is; the Android front end adds a shared public folder that needs a permission.

use std::path::PathBuf;
use wolf_text::tr;

/// The folder inside a library root that holds the games.
pub const GAMES_DIR: &str = "Games";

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

    /// The games used where they are, for a library that takes them; by default none does.
    fn linked_games(&self) -> Option<super::LinkedGames> {
        None
    }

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

/// The plain rule: the games are in `Games` below `root`, which is also where the media scanner's
/// marker goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppFolders {
    root: Option<PathBuf>,
    label: &'static str,
    make_folders: bool,
}

impl AppFolders {
    /// The app folders below `root`; `None` when the system gives no folder at all.
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            label: tr::messages_app_folder(),
            make_folders: false,
        }
    }

    /// The same, saying `label` of itself to the player ("Games folder").
    #[must_use]
    pub fn labeled(self, label: &'static str) -> Self {
        Self { label, ..self }
    }

    /// The same, making the `Games` folder when [`LibraryLocation::prepare`] runs: a front end
    /// whose player has no other way to find where games go.
    #[must_use]
    pub fn making_folders(self) -> Self {
        Self {
            make_folders: true,
            ..self
        }
    }

    /// The folder the games are in, if there is one.
    pub fn games_dir(&self) -> Option<PathBuf> {
        self.root.as_ref().map(|root| root.join(GAMES_DIR))
    }
}

impl LibraryLocation for AppFolders {
    fn game_dirs(&self) -> Vec<PathBuf> {
        self.games_dir().into_iter().collect()
    }

    fn media_marker_root(&self) -> Option<PathBuf> {
        self.root.clone()
    }

    fn soundfont_dirs(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    fn describe(&self) -> String {
        self.label.to_owned()
    }

    fn prepare(&self) {
        if self.make_folders
            && let Some(dir) = self.games_dir()
            && let Err(error) = std::fs::create_dir_all(&dir)
        {
            log::warn!("cannot make {}: {error}", dir.display());
        }
    }
}

/// Test doubles for the locations.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::path::{Path, PathBuf};

    use super::LibraryLocation;

    /// The two folders [`namesakes`] writes. Neither name has a Latin letter or digit, so both
    /// suggest one name (`game`) for what is kept by game.
    pub const NAMESAKES: [&str; 2] = ["星の庭", "月の庭"];

    /// Writes two different games with one suggested name into `games_dir`. Every test library
    /// that keeps something by game holds them, so that two games never share it unnoticed.
    pub fn namesakes(games_dir: &Path) {
        for name in NAMESAKES {
            let dir = games_dir.join(name);
            std::fs::create_dir_all(&dir).expect("a test folder");
            std::fs::write(dir.join("Data.wolf"), name).expect("a test file");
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
    fn app_folders_keep_games_below_the_root_and_the_marker_above_them() {
        let location = AppFolders::new(Some(PathBuf::from("/ext/files")));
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
        assert!(!location.can_choose_games_dir());
    }

    #[test]
    fn no_root_means_no_games_folder() {
        let location = AppFolders::new(None);
        assert_eq!(location.game_dirs(), Vec::<PathBuf>::new());
        assert_eq!(location.media_marker_root(), None);
    }

    #[test]
    fn a_label_is_what_the_player_is_told() {
        assert_eq!(
            AppFolders::new(None).labeled("Games folder").describe(),
            "Games folder"
        );
    }

    #[test]
    fn prepare_makes_the_games_folder_only_when_asked() {
        let root = std::env::temp_dir().join(format!("easywolf-appfolders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        AppFolders::new(Some(root.clone())).prepare();
        assert!(!root.join("Games").exists());
        AppFolders::new(Some(root.clone()))
            .making_folders()
            .prepare();
        assert!(root.join("Games").is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }
}
