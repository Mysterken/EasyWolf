//! The optional `keys.toml` a player may keep for archives that need more than the built-in
//! framing parameters.
//!
//! Nothing ships: with no file anywhere, start-up is silent and the registry keeps its platform
//! default. A file adds to what the registry already holds ([`wolf_host::ContainerRegistry::merge_archive_keys`]),
//! it never replaces it. The places looked in are, in order, the folder of the executable, the
//! game's folder and the user's configuration folder. A file named on the command line (or by
//! `EASYWOLF_KEYS_FILE`) must exist and parse; a file found by the search that does not parse is
//! reported as a warning and skipped. No message here repeats what a file contains.

use std::io;
use std::path::{Path, PathBuf};

use wolf_parsers::ArchiveKeyConfig;

/// The name of the file looked for.
pub const KEYS_FILE_NAME: &str = "keys.toml";

/// The operating system family the configuration folder follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    MacOs,
    /// Linux and the other Unixes.
    Other,
}

impl HostOs {
    /// The system this was built for.
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }
}

/// Where the search looks, as plain values so a test can pass its own.
pub struct SearchPlaces<'a> {
    /// The folder the executable is in.
    pub exe_dir: Option<&'a Path>,
    /// The folder of the game: the game folder itself, or the one an archive sits in.
    pub game_dir: Option<&'a Path>,
    /// A variable of the environment.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub os: HostOs,
}

/// The user's configuration folder for the player, if the environment names one.
fn config_dir(places: &SearchPlaces<'_>) -> Option<PathBuf> {
    let var = |name: &str| (places.env)(name).filter(|value| !value.trim().is_empty());
    match places.os {
        HostOs::Windows => var("APPDATA").map(|dir| PathBuf::from(dir).join("EasyWolf")),
        HostOs::MacOs => {
            var("HOME").map(|home| PathBuf::from(home).join("Library/Application Support/EasyWolf"))
        }
        HostOs::Other => var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|dir| dir.join("easywolf")),
    }
}

/// The files the search would read, without repeats, in the order they are merged.
pub fn discovery_paths(places: &SearchPlaces<'_>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let candidates = [
        places.exe_dir.map(Path::to_path_buf),
        places.game_dir.map(Path::to_path_buf),
        config_dir(places),
    ];
    for dir in candidates.into_iter().flatten() {
        let path = dir.join(KEYS_FILE_NAME);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// Merges the files of `auto` that exist and parse, then `explicit`, into one set.
///
/// A path of `auto` that is absent is skipped without a word; one that cannot be read or does not
/// parse is skipped with a warning. `read` is how a file's text is fetched.
///
/// # Errors
///
/// `explicit` cannot be read or does not parse; the message names the path and the line or field.
pub fn load_with(
    explicit: Option<&Path>,
    auto: &[PathBuf],
    read: &dyn Fn(&Path) -> io::Result<String>,
) -> Result<Option<ArchiveKeyConfig>, String> {
    let mut merged: Option<ArchiveKeyConfig> = None;
    let mut add = |config: ArchiveKeyConfig| {
        merged
            .get_or_insert_with(ArchiveKeyConfig::empty)
            .merge(config);
    };
    for path in auto {
        if explicit == Some(path.as_path()) {
            continue;
        }
        match read(path) {
            Ok(text) => match ArchiveKeyConfig::from_str(&text) {
                Ok(config) => add(config),
                Err(error) => log::warn!("ignoring {}: {error}", path.display()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => log::warn!("cannot read {}: {}", path.display(), error.kind()),
        }
    }
    if let Some(path) = explicit {
        let text = read(path).map_err(|error| {
            format!(
                "--keys-file {}: cannot read it ({})",
                path.display(),
                error.kind()
            )
        })?;
        let config = ArchiveKeyConfig::from_str(&text)
            .map_err(|error| format!("--keys-file {}: {error}", path.display()))?;
        add(config);
    }
    Ok(merged)
}

/// [`load_with`] reading the real file system.
///
/// # Errors
///
/// As [`load_with`].
pub fn load(
    explicit: Option<&Path>,
    places: &SearchPlaces<'_>,
) -> Result<Option<ArchiveKeyConfig>, String> {
    load_with(explicit, &discovery_paths(places), &|path| {
        std::fs::read_to_string(path)
    })
}

/// The folder a game named on the command line lives in: the folder itself, or the one holding
/// an archive.
pub fn game_dir_of(game: &Path) -> Option<PathBuf> {
    if game.is_dir() {
        Some(game.to_path_buf())
    } else {
        game.parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(Path::to_path_buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::cell::RefCell;
    use std::collections::HashMap;

    const SALT_A: &str = "v8_350_salts = [\"000102\"]\n";
    const SALT_B: &str = "v8_350_salts = [\"AABBCC\"]\n";

    fn env_of(pairs: &[(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        move |name| map.get(name).map(|value| (*value).to_owned())
    }

    fn places<'a>(
        env: &'a dyn Fn(&str) -> Option<String>,
        os: HostOs,
        exe: Option<&'a Path>,
        game: Option<&'a Path>,
    ) -> SearchPlaces<'a> {
        SearchPlaces {
            exe_dir: exe,
            game_dir: game,
            env,
            os,
        }
    }

    fn files(entries: &[(&str, &str)]) -> impl Fn(&Path) -> io::Result<String> + use<> {
        let map: HashMap<PathBuf, String> = entries
            .iter()
            .map(|&(path, text)| (PathBuf::from(path), text.to_owned()))
            .collect();
        move |path| {
            map.get(path)
                .cloned()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
    }

    /// An `XDG_CONFIG_HOME` the host calls absolute (the search ignores a relative one): a
    /// Windows path needs a drive.
    #[cfg(windows)]
    const ABSOLUTE_CFG: &str = r"C:\cfg";
    #[cfg(not(windows))]
    const ABSOLUTE_CFG: &str = "/cfg";

    #[test]
    fn the_search_covers_the_executable_the_game_and_the_config_folder() {
        let env = env_of(&[("XDG_CONFIG_HOME", ABSOLUTE_CFG), ("HOME", "/home/p")]);
        let found = discovery_paths(&places(
            &env,
            HostOs::Other,
            Some(Path::new("/opt/easywolf")),
            Some(Path::new("/games/one")),
        ));
        assert_eq!(
            found,
            // Built with `join`, as the search builds them: on Windows the separator it adds is `\`.
            vec![
                Path::new("/opt/easywolf").join("keys.toml"),
                Path::new("/games/one").join("keys.toml"),
                Path::new(ABSOLUTE_CFG).join("easywolf").join("keys.toml"),
            ]
        );
    }

    #[test]
    fn the_config_folder_follows_the_operating_system() {
        let other = |pairs: &[(&'static str, &'static str)]| {
            let env = env_of(pairs);
            discovery_paths(&places(&env, HostOs::Other, None, None))
        };
        assert_eq!(
            other(&[("HOME", "/home/p")]),
            vec![PathBuf::from("/home/p/.config/easywolf/keys.toml")]
        );
        // A relative or blank XDG_CONFIG_HOME is ignored, as the specification says.
        assert_eq!(
            other(&[("XDG_CONFIG_HOME", "rel"), ("HOME", "/home/p")]),
            vec![PathBuf::from("/home/p/.config/easywolf/keys.toml")]
        );
        assert_eq!(
            other(&[("XDG_CONFIG_HOME", " "), ("HOME", "/home/p")]),
            vec![PathBuf::from("/home/p/.config/easywolf/keys.toml")]
        );
        assert!(other(&[]).is_empty());

        let env = env_of(&[("APPDATA", "C:/Users/p/AppData/Roaming")]);
        assert_eq!(
            discovery_paths(&places(&env, HostOs::Windows, None, None)),
            vec![PathBuf::from(
                "C:/Users/p/AppData/Roaming/EasyWolf/keys.toml"
            )]
        );
        let env = env_of(&[("HOME", "/Users/p")]);
        assert_eq!(
            discovery_paths(&places(&env, HostOs::MacOs, None, None)),
            vec![PathBuf::from(
                "/Users/p/Library/Application Support/EasyWolf/keys.toml"
            )]
        );
    }

    #[test]
    fn a_folder_that_is_searched_twice_is_read_once() {
        let env = env_of(&[]);
        let dir = Path::new("/same");
        let found = discovery_paths(&places(&env, HostOs::Other, Some(dir), Some(dir)));
        assert_eq!(found, vec![PathBuf::from("/same/keys.toml")]);
    }

    #[test]
    fn no_file_anywhere_is_not_an_error_and_adds_nothing() {
        let auto = vec![PathBuf::from("/a/keys.toml"), PathBuf::from("/b/keys.toml")];
        assert_eq!(load_with(None, &auto, &files(&[])), Ok(None));
    }

    #[test]
    fn every_file_found_is_merged_and_the_explicit_one_too() {
        let auto = vec![PathBuf::from("/a/keys.toml"), PathBuf::from("/b/keys.toml")];
        let read = files(&[("/a/keys.toml", SALT_A), ("/b/keys.toml", SALT_B)]);
        let merged = load_with(None, &auto, &read).unwrap().unwrap();
        assert_eq!(merged.len(), 2);

        let read = files(&[
            ("/a/keys.toml", SALT_A),
            ("/b/keys.toml", SALT_B),
            ("/x/mine.toml", "v8_350_salts = [\"112233\"]\n"),
        ]);
        let merged = load_with(Some(Path::new("/x/mine.toml")), &auto, &read)
            .unwrap()
            .unwrap();
        assert_eq!(merged.len(), 3);
    }

    #[test]
    fn a_found_file_that_does_not_parse_is_skipped_not_fatal() {
        let auto = vec![PathBuf::from("/a/keys.toml"), PathBuf::from("/b/keys.toml")];
        let read = files(&[
            ("/a/keys.toml", "this is not toml ="),
            ("/b/keys.toml", SALT_B),
        ]);
        let merged = load_with(None, &auto, &read).unwrap().unwrap();
        assert_eq!(merged.len(), 1);
    }

    #[test]
    fn a_missing_explicit_file_is_an_error_that_names_the_path() {
        let error = load_with(Some(Path::new("/x/none.toml")), &[], &files(&[])).unwrap_err();
        assert!(
            error.contains("--keys-file") && error.contains("/x/none.toml"),
            "{error}"
        );
    }

    #[test]
    fn an_explicit_file_that_does_not_parse_names_the_path_and_the_line_never_the_bytes() {
        let text = "v8_350_salts = [\"DEADBEEF\"]\n";
        let read = files(&[("/x/mine.toml", text)]);
        let error = load_with(Some(Path::new("/x/mine.toml")), &[], &read).unwrap_err();
        assert!(error.contains("/x/mine.toml"), "{error}");
        assert!(error.contains("line 1"), "{error}");
        assert!(!error.to_ascii_uppercase().contains("DEADBEEF"), "{error}");
    }

    #[test]
    fn an_explicit_path_is_not_read_twice_when_the_search_finds_it_too() {
        let reads = RefCell::new(0_u32);
        let read = |path: &Path| {
            *reads.borrow_mut() += 1;
            files(&[("/a/keys.toml", SALT_A)])(path)
        };
        let auto = vec![PathBuf::from("/a/keys.toml")];
        let merged = load_with(Some(Path::new("/a/keys.toml")), &auto, &read)
            .unwrap()
            .unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(*reads.borrow(), 1);
    }

    #[test]
    fn the_game_folder_is_the_folder_or_the_one_an_archive_sits_in() {
        assert_eq!(
            game_dir_of(Path::new("/games/pack.zip")),
            Some(PathBuf::from("/games"))
        );
        assert_eq!(game_dir_of(Path::new("pack.zip")), None);
        let dir = std::env::temp_dir();
        assert_eq!(game_dir_of(&dir), Some(dir));
    }
}
