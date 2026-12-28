//! Where a library keeps what is not the games: the saves and their backups, the details the player
//! changed, the per-game settings, the controls cache and the patches. A front end decides the roots
//! once ([`LibraryPaths::under`]) and the library asks here for every name.

use std::path::{Path, PathBuf};

use wolf_parsers::protection::is_font_file_name;

use crate::EngineHost;

/// The folders a library keeps its data in. The names below the roots are the engine's, the same
/// on every platform, so a library moved between front ends keeps working.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryPaths {
    /// The folder games are added to: `Games` in the library root.
    pub games_dir: PathBuf,
    /// A game's saves are at `<saves_dir>/<slug>/`, where the game finds its `Save` folder.
    pub saves_dir: PathBuf,
    /// The backup of a game's saves before an import changes them: `<saves_backup_dir>/<slug>/`.
    pub saves_backup_dir: PathBuf,
    /// The title, version and icon the player changed: `<metadata_dir>/<slug>.ini` and `.icon`.
    pub metadata_dir: PathBuf,
    /// A game's overrides of the system settings: `<settings_dir>/<slug>.ini`.
    pub settings_dir: PathBuf,
    /// What was found of the controls each game reads: `<controls_dir>/<slug>.controls`. A cache.
    pub controls_dir: PathBuf,
    /// The patches laid over the games: `<patches_dir>/<slug>/<patch id>/`.
    pub patches_dir: PathBuf,
    /// Which games are new and when each was last played: `<state_dir>/new_games.txt` and
    /// `recent_games.txt` ([`super::LibraryState`]).
    pub state_dir: PathBuf,
}

impl LibraryPaths {
    /// The paths of a library whose games and patches are below `library_root` (`Games`, `Patches`)
    /// and whose saves and per-game files are below `private_root` (`Saves`, `SavesBackup`,
    /// `GameMetadata`, `GameSettings`, `GameControls`, `LibraryState`). The two are one folder where nothing
    /// separates what the player may see from what the app keeps.
    pub fn under(library_root: &Path, private_root: &Path) -> Self {
        Self {
            games_dir: library_root.join("Games"),
            saves_dir: private_root.join("Saves"),
            saves_backup_dir: private_root.join("SavesBackup"),
            metadata_dir: private_root.join("GameMetadata"),
            settings_dir: private_root.join("GameSettings"),
            controls_dir: private_root.join("GameControls"),
            patches_dir: library_root.join("Patches"),
            state_dir: private_root.join("LibraryState"),
        }
    }

    /// [`LibraryPaths::under`] with one root for everything.
    pub fn in_root(root: &Path) -> Self {
        Self::under(root, root)
    }
}

/// The game folder of the data source `data_dir`, where the saves, the text files and the
/// game's fonts live: the folder around a loose `Data` folder or around a `.wolf` archive given
/// as the data source, and `data_dir` itself when it is the game folder that holds the
/// archive (`Data.wolf` beside `Game.exe`, no loose `BasicData` or `MapData`). A folder named
/// `Data` (any case) is always the data folder, even when it holds only the split archives
/// (`Data/BasicData.wolf`, `Data/MapData.wolf`, ...): its parent is the game folder.
pub fn game_folder(data_dir: &Path) -> Option<&Path> {
    let named_data = data_dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("data"));
    let is_the_game_folder = !named_data
        && !data_dir.is_file()
        && !data_dir.join("BasicData").is_dir()
        && !data_dir.join("MapData").is_dir()
        && ["Data.wolf", "BasicData.wolf", "basicdata.wolf"]
            .iter()
            .any(|archive| data_dir.join(archive).is_file());
    if is_the_game_folder {
        Some(data_dir)
    } else {
        data_dir.parent()
    }
}

/// Gives `host` the fonts around the game of the data source `data_dir`, as Game.exe registers
/// them: the font files in the game folder ([`game_folder`]; the `Data` folder's own are already
/// loaded; keyless wrapped `*.ttf.wolfx`, `*.otf.wolfx` and `*.ttc.wolfx` files are found with
/// [`font_files_in`] and unwrapped in memory by the host), then the installed ones for the
/// families the game names.
pub fn load_game_fonts(host: &mut EngineHost, data_dir: Option<&Path>) {
    let fonts = data_dir
        .and_then(game_folder)
        .map(font_files_in)
        .unwrap_or_default();
    host.add_fonts_of_game_and_system(fonts);
}

/// The font files directly inside `dir`, with their bytes, in path order: the fonts a game
/// ships beside its `Data` folder, which `Game.exe` registers at start.
///
/// A font file is a `*.ttf`, `*.otf` or `*.ttc`, plain or wrapped (`*.ttf.wolfx`, `*.otf.wolfx`,
/// `*.ttc.wolfx`), in any letter case ([`is_font_file_name`]); a `.wolfx` file that is not a font
/// is never listed. The bytes are returned as stored: a wrapped font is unwrapped in memory by
/// [`crate::fonts::FontLibrary::add_font_data`] and never written out.
pub fn font_files_in(dir: &Path) -> Vec<Vec<u8>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(is_font_file_name)
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| std::fs::read(path).ok())
        .collect()
}

/// The name of the marker file that tells the system's media scanner to skip a folder and
/// everything below it.
pub const NOMEDIA_NAME: &str = ".nomedia";

/// What [`ensure_nomedia_file`] found or did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoMedia {
    /// The marker was missing and is written now.
    Created,
    /// The marker was already there and is left as it is.
    Present,
}

/// Makes sure the folder `root` holds an empty [`NOMEDIA_NAME`] file, so that the media scanner
/// skips `root` and the folders below it (`Games`, `Soundfonts`): the images and sounds of an
/// added game would otherwise fill the gallery. A file already there is not touched.
///
/// # Errors
///
/// The marker cannot be written: `root` is missing or read-only.
pub fn ensure_nomedia_file(root: &Path) -> std::io::Result<NoMedia> {
    // `create_new` makes the check and the creation one step, so that nothing is overwritten.
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(root.join(NOMEDIA_NAME))
    {
        Ok(_) => Ok(NoMedia::Created),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(NoMedia::Present),
        Err(e) => Err(e),
    }
}

/// [`ensure_nomedia_file`] for a library root, for the places that must not fail on it: a failure
/// is logged at error level (the phone's logcat shows only errors) and the app goes on. `None`, the
/// system giving no external folder, does nothing: the app's internal storage is not scanned.
pub fn hide_from_media_scanner(root: Option<&Path>) {
    let Some(root) = root else { return };
    match ensure_nomedia_file(root) {
        Ok(NoMedia::Created) => log::info!("wrote {}", root.join(NOMEDIA_NAME).display()),
        Ok(NoMedia::Present) => {}
        Err(e) => log::error!(
            "cannot write {} (the media scanner may list the games' files): {e}",
            root.join(NOMEDIA_NAME).display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn the_names_below_the_roots_are_the_engines() {
        let paths = LibraryPaths::under(Path::new("/lib"), Path::new("/priv"));
        assert_eq!(paths.games_dir, PathBuf::from("/lib/Games"));
        assert_eq!(paths.patches_dir, PathBuf::from("/lib/Patches"));
        assert_eq!(paths.saves_dir, PathBuf::from("/priv/Saves"));
        assert_eq!(paths.saves_backup_dir, PathBuf::from("/priv/SavesBackup"));
        assert_eq!(paths.metadata_dir, PathBuf::from("/priv/GameMetadata"));
        assert_eq!(paths.settings_dir, PathBuf::from("/priv/GameSettings"));
        assert_eq!(paths.controls_dir, PathBuf::from("/priv/GameControls"));
        assert_eq!(
            LibraryPaths::in_root(Path::new("/r")),
            LibraryPaths::under(Path::new("/r"), Path::new("/r"))
        );
    }
}
