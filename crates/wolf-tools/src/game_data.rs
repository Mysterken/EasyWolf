//! Where a tool finds a game's data, and the refusal to run on stand-ins.
//!
//! The engine replaces whatever it cannot load with synthetic assets, down to a whole synthetic
//! room. A tool that ran on those would report on a game it never loaded, so every tool checks
//! what was loaded before it reports.

use std::path::{Path, PathBuf};

use wolf_host::LoadedGame;

/// The stand-ins that mean no game was loaded at all.
const NO_GAME: [&str; 2] = ["game settings", "map"];
/// The archives that hold a packed game's data, in lower case.
const CORE_ARCHIVES: [&str; 2] = ["data.wolf", "basicdata.wolf"];
/// What a `Data` folder holds when the game's data is in it, in lower case.
const LOOSE_DATA: [&str; 3] = ["basicdata", "mapdata", "game.dat"];

/// Whether `dir` directly holds an entry of one of `names`, ignoring case.
fn holds(dir: &Path, names: &[&str]) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            names.contains(&name.as_str())
        })
}

/// The folder to load the game in `game` from: its `Data` folder, or `game` itself when the
/// game is packed there (`Data.wolf` or `BasicData.wolf`) and `Data/` holds no game data.
pub fn data_dir(game: &Path) -> PathBuf {
    let data = game.join("Data");
    if !holds(&data, &LOOSE_DATA) && !holds(&data, &CORE_ARCHIVES) && holds(game, &CORE_ARCHIVES) {
        game.to_path_buf()
    } else {
        data
    }
}

/// The game folder of the data folder `data_dir`: its parent, or `data_dir` itself for a game
/// packed there. The reverse of [`data_dir`].
pub fn game_dir(data_dir: &Path) -> &Path {
    let named_data = data_dir
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("data"));
    if !named_data && !holds(data_dir, &LOOSE_DATA) && holds(data_dir, &CORE_ARCHIVES) {
        data_dir
    } else {
        data_dir.parent().unwrap_or(Path::new("."))
    }
}

/// An error when any part of `game`, loaded from `data_dir`, is a synthetic stand-in.
pub fn require_complete<F>(game: &LoadedGame<F>, data_dir: &Path) -> Result<(), String> {
    refuse(&game.synthetic, data_dir)
}

/// Like [`require_complete`], but a start map whose tileset image is missing (the only stand-in
/// being `tileset texture`) passes: the tool skips and counts such maps itself.
pub fn require_complete_lenient<F>(game: &LoadedGame<F>, data_dir: &Path) -> Result<(), String> {
    let rest: Vec<&str> = game
        .synthetic
        .iter()
        .copied()
        .filter(|part| *part != "tileset texture")
        .collect();
    refuse(&rest, data_dir)
}

/// An error when no game was loaded from `data_dir`: its settings or its map are synthetic.
/// Stand-in graphics pass, for the tools that run fixtures made of data files alone.
pub fn require_game<F>(game: &LoadedGame<F>, data_dir: &Path) -> Result<(), String> {
    if NO_GAME.iter().any(|part| game.synthetic.contains(part)) {
        refuse(&game.synthetic, data_dir)
    } else {
        Ok(())
    }
}

fn refuse(synthetic: &[&str], data_dir: &Path) -> Result<(), String> {
    if synthetic.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{}: the game did not load; synthetic stand-ins for: {}",
        data_dir.display(),
        synthetic.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use wolf_host::{AssetLoader, open_dir_files};

    use super::*;

    /// An empty scratch folder, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("game_data_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_game_packed_in_its_folder_is_loaded_from_the_folder() {
        let scratch = Scratch::new("packed");
        let game = scratch.0.as_path();
        assert_eq!(data_dir(game), game.join("Data"), "nothing to load");

        std::fs::write(game.join("Data.wolf"), b"x").unwrap();
        assert_eq!(data_dir(game), game, "no Data folder");

        std::fs::create_dir(game.join("Data")).unwrap();
        std::fs::write(game.join("Data/font.ttf"), b"x").unwrap();
        assert_eq!(data_dir(game), game, "a Data folder of fonts alone");
        assert_eq!(game_dir(game), game);

        std::fs::create_dir(game.join("Data/BasicData")).unwrap();
        assert_eq!(data_dir(game), game.join("Data"), "loose data wins");
        assert_eq!(game_dir(&game.join("Data")), game);
    }

    #[test]
    fn split_archives_in_data_stay_the_data_folder() {
        let scratch = Scratch::new("split");
        let game = scratch.0.as_path();
        std::fs::create_dir(game.join("Data")).unwrap();
        std::fs::write(game.join("Data/BasicData.wolf"), b"x").unwrap();
        std::fs::write(game.join("Data.wolf"), b"x").unwrap();
        assert_eq!(data_dir(game), game.join("Data"));
    }

    #[test]
    fn an_empty_data_folder_is_no_game() {
        let scratch = Scratch::new("empty");
        let loaded = AssetLoader::load_from(Some(open_dir_files(&scratch.0)));
        for check in [require_complete, require_game] {
            let why = check(&loaded, &scratch.0).unwrap_err();
            assert!(why.contains("game settings"), "{why}");
        }
    }

    #[test]
    fn a_fixture_of_data_files_is_a_complete_game_without_base_tileset_names() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        let loaded = AssetLoader::load_from(Some(open_dir_files(&data)));
        require_game(&loaded, &data).unwrap();
        require_complete(&loaded, &data).unwrap();
    }

    #[test]
    fn lenient_passes_a_missing_tileset_image_and_nothing_else() {
        let scratch = Scratch::new("lenient");
        let mut loaded = AssetLoader::load_from(Some(open_dir_files(&scratch.0)));
        loaded.synthetic = vec!["tileset texture"];
        assert!(
            require_complete(&loaded, &scratch.0).is_err(),
            "strict refuses"
        );
        require_complete_lenient(&loaded, &scratch.0).unwrap();
        loaded.synthetic = vec!["tileset texture", "player sprite"];
        assert!(require_complete_lenient(&loaded, &scratch.0).is_err());
        loaded.synthetic = vec!["map", "tileset", "tileset texture"];
        assert!(require_complete_lenient(&loaded, &scratch.0).is_err());
    }
}
