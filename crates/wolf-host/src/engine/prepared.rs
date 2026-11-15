//! The slow, thread-agnostic part of building an [`EngineHost`]: the window skin, the fonts and
//! the shadow images of a game, which are read and parsed from its files. [`EnginePrep`] holds
//! them as plain data, so a front end can make them on a worker thread while the screen stays
//! responsive and finish the engine ([`EngineHost::from_prepared`]) on the thread that owns it.

use wolf_render::{FontEngine, Texture, WindowSkin};

use super::EngineHost;
use crate::assets::{LoadedGame, load_shadow_textures, load_window_skin};
use crate::fonts::{FontLibrary, assign_fonts, game_font_library};

/// What [`EngineHost::new`] reads from the game's files besides [`LoadedGame`]: the window skin,
/// the game's font library and the font engine loaded from it, and the shadow images.
///
/// Holds no `Rc`, so it can be made on one thread and used on another.
pub struct EnginePrep {
    pub(super) window_skin: WindowSkin,
    pub(super) fonts: FontEngine,
    pub(super) game_fonts: FontLibrary,
    pub(super) system_fonts: Option<FontLibrary>,
    pub(super) shadow_textures: Vec<Option<Texture>>,
    font_names: [String; wolf_render::FONT_SLOTS],
}

impl EnginePrep {
    /// Reads the skin, the fonts of the game's `Data` folder and the shadows of the game
    /// `loaded` describes from `loaded.files`. A game without files gets the defaults.
    pub fn new(loaded: &LoadedGame) -> Self {
        let mut fonts = FontEngine::new().with_base_size(loaded.fonts.base_size);
        fonts.set_font_mode(loaded.system_info.font_mode);
        fonts.set_line_spacing(loaded.system_info.line_spacing);
        let mut prep = Self {
            window_skin: WindowSkin::default(),
            fonts,
            game_fonts: FontLibrary::new(),
            system_fonts: None,
            shadow_textures: Vec::new(),
            font_names: loaded.fonts.names.clone(),
        };
        if let Some(files) = loaded.files.as_deref() {
            prep.window_skin = load_window_skin(files, &loaded.databases);
            prep.fonts.set_palette(prep.window_skin.text_colors.clone());
            prep.game_fonts = game_font_library(files);
            prep.assign_fonts();
            if loaded.system_info.shadows {
                prep.shadow_textures = load_shadow_textures(files, &loaded.databases);
            }
        }
        prep
    }

    /// Adds font files found outside the `Data` folder (the game folder's own) to the game's
    /// fonts and loads the families the game names from them
    /// ([`EngineHost::add_game_fonts`]).
    pub fn add_game_fonts(&mut self, fonts: impl IntoIterator<Item = Vec<u8>>) {
        for bytes in fonts {
            self.game_fonts.add_font_data(bytes);
        }
        self.assign_fonts();
    }

    /// Makes the host's installed fonts available to the game ([`EngineHost::use_system_fonts`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn use_system_fonts(&mut self) {
        self.system_fonts = Some(FontLibrary::system());
        self.assign_fonts();
    }

    fn assign_fonts(&mut self) {
        assign_fonts(
            &mut self.fonts,
            &self.font_names,
            &self.game_fonts,
            self.system_fonts.as_ref(),
        );
    }
}

impl EngineHost {
    /// [`EngineHost::new`] with the skin, the fonts and the shadows already read ([`EnginePrep`]),
    /// so that nothing slow is left to do. `loaded` must be the game `prep` was made for.
    pub fn from_prepared(loaded: LoadedGame, prep: EnginePrep) -> Self {
        Self::build(loaded, prep)
    }
}
