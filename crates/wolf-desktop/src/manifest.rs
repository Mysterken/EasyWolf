//! The pack manifest (`easywolf.toml`) of the game being launched, and what it decides before the
//! window opens: the [`SettingsPolicy`] of the desktop, the `settings.ini` the player's choices are
//! kept in, and the window's starting scale.
//!
//! A game with no manifest is played exactly as before: the `full` policy, the shared launcher
//! `settings.ini`. A game that has one (or that ships beside the executable, as a packed release
//! does) keeps its own `settings.ini` under `games/<slug>/` of the configuration folder, so one
//! game's locks and defaults never leak into another's.

use std::path::{Path, PathBuf};

use wolf_host::pack_config::{
    DesktopWindowConfig, PACK_CONFIG_FILE, PackConfig, SettingsPolicy, TargetPlatform,
};
use wolf_host::sideload::GameDescriptor;

/// Where the game being launched lives, as far as the launch knows.
#[derive(Debug, Clone, Copy, Default)]
pub struct Places<'a> {
    /// The folder of the game named on the command line (the folder itself, or the one that holds
    /// the `Game.exe` named); `None` for an archive or no argument.
    pub game_root: Option<&'a Path>,
    /// The data directory found (`Data/`, or a folder holding `Data.wolf`).
    pub data_dir: Option<&'a Path>,
    /// The folder of the running executable.
    pub exe_dir: Option<&'a Path>,
}

impl Places<'_> {
    /// The places a manifest may be, in the order they are tried: the game's folder, the data
    /// directory and the folder above it, then the executable's folder (a packed release).
    pub fn candidates(&self) -> Vec<PathBuf> {
        let above_data = self.data_dir.and_then(Path::parent);
        [self.game_root, self.data_dir, above_data, self.exe_dir]
            .into_iter()
            .flatten()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(|dir| dir.join(PACK_CONFIG_FILE))
            .collect()
    }

    /// The first manifest that exists.
    pub fn find(&self) -> Option<PathBuf> {
        self.candidates().into_iter().find(|path| path.is_file())
    }

    /// Whether the game ships beside the executable, as a packed release does: its data directory
    /// is the executable's folder or `Data/` in it.
    pub fn is_bundled(&self) -> bool {
        let (Some(data), Some(exe)) = (self.data_dir, self.exe_dir) else {
            return false;
        };
        data == exe || data.parent() == Some(exe)
    }
}

/// What the manifest decides for the game being launched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameProfile {
    /// The desktop's policy: [`SettingsPolicy::unpackaged`] with no manifest.
    pub policy: SettingsPolicy,
    /// The manifest read, if any.
    pub manifest: Option<PathBuf>,
    /// The `settings.ini` the player's choices are kept in.
    pub settings_path: PathBuf,
}

impl GameProfile {
    /// The profile of the game at `places`, titled `title`, with `shared_settings` the launcher's
    /// own `settings.ini` ([`wolf_host::preferences::default_settings_path`]). An unreadable
    /// manifest is reported and counts as none.
    pub fn discover(places: &Places<'_>, title: &str, shared_settings: PathBuf) -> Self {
        let manifest = places.find();
        let text = manifest.as_deref().and_then(|path| {
            std::fs::read_to_string(path)
                .map_err(|error| {
                    eprintln!("warning: cannot read {}: {error}", path.display());
                    log::warn!("cannot read {}: {error}", path.display());
                })
                .ok()
        });
        Self::from_manifest(text.as_deref(), manifest, places, title, shared_settings)
    }

    /// [`Self::discover`] with the manifest's text already read (`None`: there is none).
    pub fn from_manifest(
        text: Option<&str>,
        manifest: Option<PathBuf>,
        places: &Places<'_>,
        title: &str,
        shared_settings: PathBuf,
    ) -> Self {
        let policy = text.map_or_else(
            || SettingsPolicy::unpackaged(TargetPlatform::Desktop),
            |text| PackConfig::parse(text).resolve(TargetPlatform::Desktop),
        );
        let isolated = text.is_some() || places.is_bundled();
        let settings_path = if isolated {
            let root = manifest
                .as_deref()
                .and_then(Path::parent)
                .or(places.game_root);
            game_settings_path(&shared_settings, &game_slug(title, root))
        } else {
            shared_settings
        };
        Self {
            policy,
            manifest: text.and(manifest),
            settings_path,
        }
    }

    /// The settings the game starts with: the manifest's defaults, the player's saved file over
    /// them, the manifest's locks over all ([`SettingsPolicy::resolve_settings`]).
    pub fn load_settings(&self) -> wolf_host::PlayerSettings {
        let text = match std::fs::read_to_string(&self.settings_path) {
            Ok(text) => Some(text),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    log::warn!(
                        "cannot read {}: {error}; using the defaults",
                        self.settings_path.display()
                    );
                }
                None
            }
        };
        self.policy.resolve_settings(text.as_deref())
    }
}

/// The `settings.ini` of the game `slug`: `games/<slug>/settings.ini` in the folder of the
/// launcher's `shared` one.
pub fn game_settings_path(shared: &Path, slug: &str) -> PathBuf {
    let folder = shared.parent().unwrap_or_else(|| Path::new(""));
    let file = shared
        .file_name()
        .map_or_else(|| PathBuf::from("settings.ini"), PathBuf::from);
    folder.join("games").join(slug).join(file)
}

/// The folder name a game's own settings are kept under: its title, or (for a title with no
/// letter or digit of ASCII) the name of its folder, else `game`.
pub fn game_slug(title: &str, root: Option<&Path>) -> String {
    let by_title = GameDescriptor::slug_for(Path::new(""), false, Some(title));
    match root {
        Some(root) if by_title == "game" => GameDescriptor::slug_for(root, false, None),
        _ => by_title,
    }
}

/// The window's starting scale for a `width` x `height` game: the manifest's fixed one, else the
/// default ([`crate::default_window_scale`]).
pub fn startup_scale(window: DesktopWindowConfig, width: u32, height: u32) -> u32 {
    window
        .window_scale
        .factor()
        .unwrap_or_else(|| crate::default_window_scale(width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_host::pack_config::{PackPreset, WindowScale};

    fn temp(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "easywolf-manifest-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn shared() -> PathBuf {
        PathBuf::from("/config/easywolf/settings.ini")
    }

    #[test]
    fn the_manifest_is_looked_for_in_the_game_then_beside_the_data_then_the_executable() {
        let places = Places {
            game_root: Some(Path::new("/games/quest")),
            data_dir: Some(Path::new("/games/quest/Data")),
            exe_dir: Some(Path::new("/opt/easywolf")),
        };
        assert_eq!(
            places.candidates(),
            [
                "/games/quest/easywolf.toml",
                "/games/quest/Data/easywolf.toml",
                "/games/quest/easywolf.toml",
                "/opt/easywolf/easywolf.toml",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn the_first_manifest_on_disk_is_the_one_read() {
        let root = temp("find");
        let exe = root.join("bin");
        let data = root.join("game").join("Data");
        std::fs::create_dir_all(&exe).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let places = Places {
            game_root: None,
            data_dir: Some(&data),
            exe_dir: Some(&exe),
        };
        assert_eq!(places.find(), None);
        std::fs::write(exe.join(PACK_CONFIG_FILE), "preset = \"kiosk\"").unwrap();
        assert_eq!(places.find(), Some(exe.join(PACK_CONFIG_FILE)));
        let beside_data = root.join("game").join(PACK_CONFIG_FILE);
        std::fs::write(&beside_data, "preset = \"minimal\"").unwrap();
        assert_eq!(places.find(), Some(beside_data));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_game_beside_the_executable_is_bundled() {
        let exe = Path::new("/out/Quest");
        let bundled = |data: &str| {
            Places {
                game_root: None,
                data_dir: Some(Path::new(data)),
                exe_dir: Some(exe),
            }
            .is_bundled()
        };
        assert!(bundled("/out/Quest/Data"));
        assert!(bundled("/out/Quest"), "a folder holding Data.wolf");
        assert!(!bundled("/games/Quest/Data"));
        assert!(!Places::default().is_bundled());
    }

    #[test]
    fn no_manifest_keeps_the_full_policy_and_the_shared_settings() {
        let places = Places {
            game_root: Some(Path::new("/games/quest")),
            data_dir: Some(Path::new("/games/quest/Data")),
            exe_dir: Some(Path::new("/opt/easywolf")),
        };
        let profile = GameProfile::from_manifest(None, None, &places, "Quest", shared());
        assert_eq!(
            profile.policy,
            SettingsPolicy::unpackaged(TargetPlatform::Desktop)
        );
        assert_eq!(profile.manifest, None);
        assert_eq!(profile.settings_path, shared());
    }

    #[test]
    fn a_manifest_gives_the_game_settings_of_its_own() {
        let manifest = PathBuf::from("/games/quest/easywolf.toml");
        let places = Places {
            game_root: Some(Path::new("/games/quest")),
            data_dir: Some(Path::new("/games/quest/Data")),
            exe_dir: None,
        };
        let profile = GameProfile::from_manifest(
            Some("preset = \"kiosk\""),
            Some(manifest.clone()),
            &places,
            "Moon Quest II",
            shared(),
        );
        assert_eq!(profile.policy.preset(), PackPreset::Kiosk);
        assert_eq!(profile.policy.platform(), TargetPlatform::Desktop);
        assert_eq!(profile.manifest, Some(manifest));
        assert_eq!(
            profile.settings_path,
            PathBuf::from("/config/easywolf/games/moon-quest-ii/settings.ini")
        );
    }

    #[test]
    fn a_bundled_game_without_a_manifest_still_keeps_its_own_settings() {
        let places = Places {
            game_root: None,
            data_dir: Some(Path::new("/out/Quest/Data")),
            exe_dir: Some(Path::new("/out/Quest")),
        };
        let profile = GameProfile::from_manifest(None, None, &places, "Quest", shared());
        assert_eq!(
            profile.policy,
            SettingsPolicy::unpackaged(TargetPlatform::Desktop)
        );
        assert_eq!(
            profile.settings_path,
            PathBuf::from("/config/easywolf/games/quest/settings.ini")
        );
    }

    #[test]
    fn a_title_with_no_ascii_falls_back_to_the_folder_name() {
        assert_eq!(game_slug("Moon Quest", None), "moon-quest");
        let root = Path::new("/games/Tsuki-RPG");
        assert_eq!(game_slug("月のクエスト", Some(root)), "tsuki-rpg");
        assert_eq!(game_slug("月のクエスト", None), "game");
    }

    #[test]
    fn a_game_settings_path_sits_under_games_beside_the_shared_one() {
        assert_eq!(
            game_settings_path(&shared(), "q"),
            PathBuf::from("/config/easywolf/games/q/settings.ini")
        );
        assert_eq!(
            game_settings_path(Path::new("settings.ini"), "q"),
            PathBuf::from("games/q/settings.ini")
        );
    }

    #[test]
    fn locks_hold_over_the_saved_settings_file() {
        let root = temp("locks");
        let path = root.join("settings.ini");
        std::fs::write(&path, "developer_options=1\nmaster_volume=40\n").unwrap();
        let manifest = "preset = \"commercial\"\n[defaults]\nbgm_volume = 55\n";
        let mut profile = GameProfile::from_manifest(
            Some(manifest),
            Some(root.join(PACK_CONFIG_FILE)),
            &Places::default(),
            "Quest",
            shared(),
        );
        profile.settings_path = path;
        let settings = profile.load_settings();
        assert!(!settings.developer_options, "locked off by the preset");
        assert_eq!(settings.master_volume, 40, "the player's");
        assert_eq!(settings.bgm_volume, 55, "the pack's default");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_fixed_window_scale_overrides_the_default_one() {
        let mut window = DesktopWindowConfig::default();
        assert_eq!(startup_scale(window, 320, 240), 2);
        assert_eq!(startup_scale(window, 640, 480), 1);
        window.window_scale = WindowScale::fixed(3);
        assert_eq!(startup_scale(window, 320, 240), 3);
        assert_eq!(startup_scale(window, 640, 480), 3);
    }
}
