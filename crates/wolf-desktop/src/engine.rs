//! The desktop's game runner: [`EngineHost`] over the `Data` folder on
//! disk, with saves and text files in the game folder around it.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_core::StepUnit;
use wolf_host::library::font_files_in;
use wolf_host::{DiskGameFolder, EngineHost, LoadedGame, SpeechEngine};

use crate::asset_loader::game_folder;
use crate::speech::DesktopSpeech;

/// The environment variable that asks for the persistent error ledger: `1`
/// writes it, `0` does not even in a dev build.
pub const ERROR_LOG_VAR: &str = "EASYWOLF_ERROR_LOG";

/// The ledger's file, in the working directory.
pub const ERROR_LOG_FILE: &str = "easywolf_errors.log";

/// Where the engine's faults are logged: [`ERROR_LOG_FILE`] when `setting`
/// (the value of [`ERROR_LOG_VAR`]) is `1`, or unset in a `dev` (debug)
/// build; nowhere otherwise.
pub fn error_log_path(setting: Option<&str>, dev: bool) -> Option<PathBuf> {
    let on = match setting {
        Some(value) => value == "1",
        None => dev,
    };
    on.then(|| PathBuf::from(ERROR_LOG_FILE))
}

/// `loaded`'s runner, keeping saves and text files in the game folder of
/// `data_dir` ([`game_folder`]) when there is one, and logging its faults
/// where [`error_log_path`] says.
pub fn desktop_host(loaded: LoadedGame, data_dir: Option<&Path>) -> EngineHost {
    let mut host = EngineHost::new(loaded);
    host.set_clock(Rc::new(wolf_host::InstantClock::new()));
    host.set_async_video(true);
    host.set_system_language(wolf_host::system_language::system_default_language());
    host.error_log_path = error_log_path(
        std::env::var(ERROR_LOG_VAR).ok().as_deref(),
        cfg!(debug_assertions),
    );
    if let Some(game_dir) = data_dir.and_then(game_folder) {
        host.set_game_folder(Rc::new(DiskGameFolder::with_data(
            game_dir,
            host.files.clone(),
        )));
    }
    host
}

/// The desktop's synthetic voice for command 122's `<<MS_VOICE_PLAY`, to
/// install with [`EngineHost::set_speech_engine`] in a game that is played
/// (a window), not in one that is only run: it starts a thread, which opens
/// the system's speech at once.
pub fn system_speech() -> Box<dyn SpeechEngine> {
    Box::new(DesktopSpeech::system())
}

/// The environment variable that turns the game's own step unit off (a
/// debug override): with `1` the characters move whole tiles, as the host did
/// before the game's unit became the default.
pub const WHOLE_TILE_STEP_VAR: &str = "EASYWOLF_WHOLE_TILE_STEP";

/// Keeps `host`'s characters in the game's own unit (half tiles when
/// Game.dat settings byte 8 is not 1), which [`EngineHost::new`] already
/// set, unless `whole_tiles` asks for the debug override. Returns whether
/// the characters move in half tiles.
pub fn configure_step_unit(host: &mut EngineHost, whole_tiles: bool) -> bool {
    if whole_tiles {
        host.events.step_unit = StepUnit::Whole;
    }
    host.events.step_unit == StepUnit::Half
}

/// Gives `host` the fonts around the game, as Game.exe registers them: the
/// font files in the game folder ([`game_folder`]; the `Data` folder's
/// own are already loaded; keyless wrapped `*.ttf.wolfx`, `*.otf.wolfx`
/// and `*.ttc.wolfx` files are found with [`font_files_in`] and unwrapped in
/// memory by the host), then the installed ones for the families the
/// game names.
pub fn load_fonts(host: &mut EngineHost, data_dir: Option<&Path>) {
    if let Some(game_dir) = data_dir.and_then(game_folder) {
        host.add_game_fonts(font_files_in(game_dir));
    }
    host.use_system_fonts();
}

#[cfg(test)]
mod tests;
