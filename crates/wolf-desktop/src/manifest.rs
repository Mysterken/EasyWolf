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

/// The manifest a packer embedded in the executable itself, and the executable it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedManifest {
    /// The text of the embedded `easywolf.toml`.
    pub text: String,
    /// The executable that carries it.
    pub exe: PathBuf,
}

/// The `easywolf.toml` embedded in the bytes of an executable: the `RCDATA` resource 1 of a
/// Windows image, else the `EWCFG1` trailer of a Linux one. `None` for an executable with neither,
/// with a damaged trailer, or whose payload is not UTF-8 text.
pub fn embedded_manifest(exe_bytes: &[u8]) -> Option<String> {
    let payload =
        wolf_packer::pe_rsrc::read_rcdata(exe_bytes, wolf_packer::pe_rsrc::RCDATA_MANIFEST_ID)
            .or_else(|| wolf_packer::desktop::read_elf_trailer(exe_bytes))?;
    let text = String::from_utf8(payload).ok()?;
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// The manifest embedded in the running executable, if there is one. An executable that cannot be
/// read has none: the launch goes on with the loose manifest.
pub fn embedded_manifest_of_current_exe() -> Option<EmbeddedManifest> {
    let exe = std::env::current_exe().ok()?;
    let bytes = std::fs::read(&exe).ok()?;
    let text = embedded_manifest(&bytes)?;
    Some(EmbeddedManifest { text, exe })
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
    /// own `settings.ini` ([`wolf_host::preferences::default_settings_path`]). A manifest
    /// `embedded` in the executable has strict precedence over any loose `easywolf.toml`, so a
    /// player cannot lift the pack's locks by dropping a file beside the executable. An
    /// unreadable loose manifest is reported and counts as none.
    pub fn discover(
        places: &Places<'_>,
        embedded: Option<EmbeddedManifest>,
        title: &str,
        shared_settings: PathBuf,
    ) -> Self {
        if let Some(EmbeddedManifest { text, exe }) = embedded {
            return Self::from_manifest(Some(&text), Some(exe), places, title, shared_settings);
        }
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
            let slug = policy
                .branding()
                .save_folder
                .as_deref()
                .and_then(wolf_host::pack_config::sanitize_save_folder)
                .unwrap_or_else(|| game_slug(title, root));
            game_settings_path(&shared_settings, &slug)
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

/// The title of the game window: the manifest's `branding.window_title` when it names one (it
/// wins over the title the game sets itself, system string 60), else what the game set
/// (`game_set`), else the game's own `title`.
pub fn window_title(policy: &SettingsPolicy, title: &str, game_set: Option<String>) -> String {
    let branded = policy
        .branding()
        .window_title
        .as_deref()
        .map(str::trim)
        .filter(|branded| !branded.is_empty());
    branded.map_or_else(
        || game_set.unwrap_or_else(|| title.to_owned()),
        str::to_owned,
    )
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

    /// A Linux executable with `toml` embedded as the packer's trailer.
    fn elf_with(toml: &str) -> Vec<u8> {
        let exe = b"\x7fELF synthetic executable body".to_vec();
        wolf_packer::desktop::append_elf_trailer(&exe, toml.as_bytes()).unwrap()
    }

    #[test]
    fn an_embedded_manifest_is_read_from_the_executable_bytes() {
        let exe = elf_with("preset = \"commercial\"\n");
        assert_eq!(
            embedded_manifest(&exe).as_deref(),
            Some("preset = \"commercial\"\n")
        );
        // A byte-order mark in front of the text does not reach the parser.
        let marked = elf_with("\u{feff}preset = \"kiosk\"\n");
        assert_eq!(
            embedded_manifest(&marked).as_deref(),
            Some("preset = \"kiosk\"\n")
        );
    }

    #[test]
    fn an_executable_without_a_manifest_or_with_a_damaged_one_has_none() {
        assert_eq!(embedded_manifest(b"\x7fELF plain executable"), None);
        assert_eq!(embedded_manifest(b""), None);
        let mut exe = elf_with("preset = \"kiosk\"\n");
        let crc_at = exe.len() - 12;
        exe[crc_at] ^= 0xff;
        assert_eq!(
            embedded_manifest(&exe),
            None,
            "the checksum no longer matches"
        );
        let not_text =
            wolf_packer::desktop::append_elf_trailer(b"\x7fELF", &[0xff, 0xfe, 0xfd]).unwrap();
        assert_eq!(
            embedded_manifest(&not_text),
            None,
            "the payload is not UTF-8"
        );
    }

    #[test]
    fn the_embedded_manifest_wins_over_a_loose_one_beside_the_executable() {
        let dir = temp("embedded");
        std::fs::write(
            dir.join(PACK_CONFIG_FILE),
            "preset = \"full\"\n[branding]\nwindow_title = \"Loose\"\n",
        )
        .unwrap();
        let places = Places {
            game_root: None,
            data_dir: Some(&dir.join("Data")),
            exe_dir: Some(&dir),
        };
        let loose = GameProfile::discover(&places, None, "Quest", shared());
        assert_eq!(loose.policy.preset(), PackPreset::Full);
        assert_eq!(loose.manifest, Some(dir.join(PACK_CONFIG_FILE)));

        let exe = dir.join("Game");
        let text = embedded_manifest(&elf_with(
            "preset = \"kiosk\"\n[branding]\nwindow_title = \"Embedded\"\n",
        ))
        .unwrap();
        let embedded = EmbeddedManifest {
            text,
            exe: exe.clone(),
        };
        let profile = GameProfile::discover(&places, Some(embedded), "Quest", shared());
        assert_eq!(profile.policy.preset(), PackPreset::Kiosk);
        assert_eq!(profile.manifest, Some(exe));
        assert_eq!(
            window_title(&profile.policy, "Quest", None),
            "Embedded",
            "not the loose file's title"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn with_nothing_embedded_the_loose_manifest_still_counts() {
        let dir = temp("loose");
        std::fs::write(dir.join(PACK_CONFIG_FILE), "preset = \"minimal\"\n").unwrap();
        let places = Places {
            game_root: Some(&dir),
            data_dir: None,
            exe_dir: None,
        };
        let profile = GameProfile::discover(&places, None, "Quest", shared());
        assert_eq!(profile.policy.preset(), PackPreset::Minimal);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn branding_save_folder_names_the_settings_folder() {
        let text = "[branding]\nsave_folder = \"My Saves\"\n";
        let profile = GameProfile::from_manifest(
            Some(text),
            Some(PathBuf::from("/games/q/easywolf.toml")),
            &Places::default(),
            "Moon Quest",
            shared(),
        );
        assert_eq!(
            profile.settings_path,
            PathBuf::from("/config/easywolf/games/My Saves/settings.ini"),
            "the sanitized folder, not the title's slug"
        );
        // A name that is a path, not a folder, is dropped by the parser: the slug applies.
        let bad = "[branding]\nsave_folder = \"../escape\"\n";
        let profile = GameProfile::from_manifest(
            Some(bad),
            Some(PathBuf::from("/games/q/easywolf.toml")),
            &Places::default(),
            "Moon Quest",
            shared(),
        );
        assert_eq!(
            profile.settings_path,
            PathBuf::from("/config/easywolf/games/moon-quest/settings.ini")
        );
    }

    #[test]
    fn branding_window_title_wins_over_the_games_own_titles() {
        let branded = PackConfig::parse("[branding]\nwindow_title = \"  Dark Pixel RPG \"\n")
            .resolve(TargetPlatform::Desktop);
        assert_eq!(window_title(&branded, "Quest", None), "Dark Pixel RPG");
        assert_eq!(
            window_title(&branded, "Quest", Some("Chapter 2".to_owned())),
            "Dark Pixel RPG",
            "system string 60 does not override the pack's title"
        );
        let plain = SettingsPolicy::unpackaged(TargetPlatform::Desktop);
        assert_eq!(window_title(&plain, "Quest", None), "Quest");
        assert_eq!(
            window_title(&plain, "Quest", Some("Chapter 2".to_owned())),
            "Chapter 2"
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
