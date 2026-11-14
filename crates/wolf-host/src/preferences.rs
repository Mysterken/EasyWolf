//! Where a native front end keeps the player's settings, and reading and writing them there.
//!
//! The file is `settings.ini` in the platform's per-user configuration folder, one `EasyWolf`
//! folder of its own: `$XDG_CONFIG_HOME/easywolf` (else `~/.config/easywolf`) on Linux,
//! `%APPDATA%\EasyWolf` on Windows and `~/Library/Application Support/EasyWolf` on macOS.
//! When the environment names none of them the file is `./settings.ini`.

use std::path::{Path, PathBuf};

use crate::PlayerSettings;

/// The file name of the settings.
const FILE_NAME: &str = "settings.ini";

/// Whose configuration folder rules apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Linux and the other Unix systems that follow the XDG layout.
    Linux,
    /// Windows.
    Windows,
    /// macOS.
    MacOs,
}

impl Platform {
    /// The platform this program was built for.
    pub const fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// The settings file for `platform`, with `env` reading the environment variables.
pub fn settings_path_for(platform: Platform, env: &dyn Fn(&str) -> Option<String>) -> PathBuf {
    let var = |name: &str| env(name).filter(|value| !value.is_empty());
    let folder = match platform {
        Platform::Linux => var("XDG_CONFIG_HOME")
            // The XDG rule: a relative path in the variable is invalid and ignored.
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|base| base.join("easywolf")),
        Platform::Windows => var("APPDATA").map(|base| PathBuf::from(base).join("EasyWolf")),
        Platform::MacOs => var("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("EasyWolf")
        }),
    };
    folder.unwrap_or_default().join(FILE_NAME)
}

/// The settings file of this machine's player.
pub fn default_settings_path() -> PathBuf {
    settings_path_for(Platform::current(), &|name| std::env::var(name).ok())
}

/// The settings file, read once at start and written when the player changes something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    /// Creates a store that keeps the settings in the file `path`.
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Returns the file the settings are kept in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The saved settings; the defaults when there are none.
    pub fn load(&self) -> PlayerSettings {
        PlayerSettings::load(&self.path)
    }

    /// Writes `settings` atomically. A failure is logged and the game goes on: a read-only
    /// folder must not stop anyone playing.
    pub fn save(&self, settings: &PlayerSettings) {
        if let Err(error) = settings.save(&self.path) {
            eprintln!("warning: cannot save {}: {error}", self.path.display());
            log::warn!("cannot save {}: {error}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_prefers_xdg_config_home_then_home() {
        let both = env(&[("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/home/p")]);
        assert_eq!(
            settings_path_for(Platform::Linux, &both),
            PathBuf::from("/xdg/easywolf/settings.ini")
        );
        let home = env(&[("HOME", "/home/p")]);
        assert_eq!(
            settings_path_for(Platform::Linux, &home),
            PathBuf::from("/home/p/.config/easywolf/settings.ini")
        );
        // An empty or relative XDG_CONFIG_HOME is ignored, as the XDG rules say.
        let empty = env(&[("XDG_CONFIG_HOME", ""), ("HOME", "/home/p")]);
        assert_eq!(
            settings_path_for(Platform::Linux, &empty),
            PathBuf::from("/home/p/.config/easywolf/settings.ini")
        );
        let relative = env(&[("XDG_CONFIG_HOME", "conf"), ("HOME", "/home/p")]);
        assert_eq!(
            settings_path_for(Platform::Linux, &relative),
            PathBuf::from("/home/p/.config/easywolf/settings.ini")
        );
    }

    #[test]
    fn windows_uses_appdata() {
        let vars = env(&[("APPDATA", r"C:\Users\p\AppData\Roaming"), ("HOME", "/x")]);
        assert_eq!(
            settings_path_for(Platform::Windows, &vars),
            PathBuf::from(r"C:\Users\p\AppData\Roaming")
                .join("EasyWolf")
                .join("settings.ini")
        );
    }

    #[test]
    fn macos_uses_application_support_below_home() {
        let vars = env(&[("HOME", "/Users/p"), ("XDG_CONFIG_HOME", "/ignored")]);
        assert_eq!(
            settings_path_for(Platform::MacOs, &vars),
            PathBuf::from("/Users/p/Library/Application Support/EasyWolf/settings.ini")
        );
    }

    #[test]
    fn without_a_home_the_file_is_beside_the_working_directory() {
        let none = env(&[]);
        for platform in [Platform::Linux, Platform::Windows, Platform::MacOs] {
            assert_eq!(
                settings_path_for(platform, &none),
                PathBuf::from("settings.ini")
            );
        }
        let blank = env(&[("HOME", ""), ("APPDATA", "")]);
        assert_eq!(
            settings_path_for(Platform::Windows, &blank),
            PathBuf::from("settings.ini")
        );
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "easywolf-settings-store-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn settings_round_trip_through_the_file_and_create_their_folder() {
        let dir = scratch("round-trip");
        let store = SettingsStore::new(dir.join("nested/easywolf/settings.ini"));
        assert_eq!(store.load(), PlayerSettings::default(), "no file yet");

        let settings = PlayerSettings {
            master_volume: 35,
            bgm_volume: 60,
            se_volume: 10,
            developer_options: true,
            no_clip: true,
            hud_mode: crate::HudMode::Detailed,
            unknown: vec![("from_the_future".to_owned(), "1".to_owned())],
            ..PlayerSettings::default()
        };
        store.save(&settings);
        assert!(store.path().is_file());
        assert_eq!(store.load(), settings);
        // Nothing is left beside the file by the atomic write.
        let siblings: Vec<_> = std::fs::read_dir(store.path().parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(siblings, vec![std::ffi::OsString::from("settings.ini")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_file_gives_the_defaults_and_an_unwritable_path_does_not_panic() {
        let dir = scratch("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.ini");
        std::fs::write(&path, b"\xff\xfe not a settings file \x00").unwrap();
        assert_eq!(SettingsStore::new(path).load(), PlayerSettings::default());

        // A file where the folder should be: the save fails and is only logged.
        let blocked = dir.join("blocked");
        std::fs::write(&blocked, b"x").unwrap();
        SettingsStore::new(blocked.join("settings.ini")).save(&PlayerSettings::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
