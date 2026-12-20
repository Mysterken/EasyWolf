//! Save storage: where the game's saves and text files live.

use super::*;

impl EngineHost {
    /// Installs `files` as the save files commands 220..222 use. The strings
    /// of a Game.exe save are read in the game's text encoding, the one
    /// `Game.dat` selects.
    pub fn set_save_files(&mut self, files: Rc<dyn SaveFiles>) {
        self.events.world.saves = self.saves_in(files);
    }

    /// The saves in `files`, in the game's text encoding and, when the game's
    /// build is one whose saves are decoded, written as Game.exe saves.
    pub(super) fn saves_in(&self, files: Rc<dyn SaveFiles>) -> Saves {
        Saves::new(files)
            .with_encoding(self.events.world.text_encoding)
            .with_native_magic(self.start.system_info.native_save_magic)
            .with_executable_magic(self.start.system_info.executable_save_magic)
            .with_screen_width(self.start.system_info.screen_width)
            .with_title(&self.start.title)
            .with_bank_capacities(self.events.world.databases.bank_capacities())
    }

    /// Installs the game folder (the parent of `Data`; event paths read
    /// `Data/...`): save files for commands 220..222 and command 122's text
    /// files. Without one, saves and text files are missing.
    pub fn set_game_folder<F: SaveFiles + StringHost + 'static>(&mut self, folder: Rc<F>) {
        self.events.world.strings = StringServices::new(self.speech.voiced(folder.clone()));
        self.events.world.saves = self.saves_in(folder);
    }

    /// Installs `engine` as the voice of command 122's `<<MS_VOICE_PLAY`,
    /// silencing the one before it. It stays when the game folder changes.
    /// Without one, a game folder with a voice of its own still speaks.
    pub fn set_speech_engine(&mut self, engine: Box<dyn SpeechEngine>) {
        self.speech.install(engine);
    }
}
