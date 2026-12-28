//! The slow, thread-agnostic part of building an [`EngineHost`]: the window skin, the fonts and
//! the shadow images of a game, which are read and parsed from its files. [`EnginePrep`] holds
//! them as plain data, so a front end can make them on a worker thread while the screen stays
//! responsive and finish the engine (`from_prepared`) on the thread that owns it.

use wolf_core::CompatProfile;
use wolf_render::{FontEngine, Texture, WindowSkin};

use super::EngineHost;
use crate::assets::{LoadedGame, load_shadow_textures, load_window_skin};
use crate::fonts::{FontLibrary, HostFonts, assign_fonts_on_demand, game_font_library};

/// What [`EngineHost::new`] reads from the game's files besides [`LoadedGame`]: the window skin,
/// the game's font library and the font engine loaded from it, and the shadow images.
///
/// Holds no `Rc`, so it can be made on one thread and used on another.
pub struct EnginePrep {
    pub(super) window_skin: WindowSkin,
    pub(super) fonts: FontEngine,
    pub(super) game_fonts: FontLibrary,
    pub(super) system_fonts: Option<HostFonts>,
    pub(super) shadow_textures: Vec<Option<Texture>>,
    font_names: [String; wolf_render::FONT_SLOTS],
    /// The data's profile, which decides what a font name found nowhere takes.
    compat: CompatProfile,
}

impl EnginePrep {
    /// Reads the skin, the fonts of the game's `Data` folder and the shadows of the game
    /// `loaded` describes from `loaded.files`. A game without files gets the defaults.
    pub fn new(loaded: &LoadedGame) -> Self {
        let (mut prep, has_files) = Self::read(loaded);
        if has_files {
            prep.assign_fonts();
        }
        prep
    }

    /// [`Self::new`], then [`Self::add_game_fonts`] with `fonts` and, off the web,
    /// [`Self::use_system_fonts`]: the same fonts, found with the same priority (the game's
    /// before the host's), but matched to the families the game names once, not after each step.
    /// Each match searches the font libraries and copies the font file it finds, which for a
    /// large library is the slowest part of the preparation.
    pub fn new_with_fonts(loaded: &LoadedGame, fonts: impl IntoIterator<Item = Vec<u8>>) -> Self {
        let (mut prep, _) = Self::read(loaded);
        for bytes in fonts {
            prep.game_fonts.add_font_data(bytes);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            prep.system_fonts = Some(FontLibrary::system_ref);
        }
        prep.assign_fonts();
        prep
    }

    /// Reads the skin, the game's font library and the shadows, without matching the fonts to
    /// the names the game gives them; whether the game has files to read them from.
    fn read(loaded: &LoadedGame) -> (Self, bool) {
        let mut fonts = FontEngine::new().with_base_size(loaded.fonts.base_size);
        fonts.set_font_mode(loaded.system_info.font_mode);
        fonts.set_bordered_space_two_px(loaded.system_info.compat.bordered_space_two_px);
        fonts.set_bordered_space_zero(loaded.system_info.compat.bordered_space_zero);
        fonts.set_space_advance_half_round(loaded.system_info.compat.space_advance_half_round);
        fonts.set_ay_resets_line_height(loaded.system_info.compat.ay_resets_line_height);
        fonts.set_empty_line_skips_spacing(loaded.system_info.compat.empty_line_skips_spacing);
        fonts.set_pen_y_records_before_move(loaded.system_info.compat.pen_y_records_before_move);
        fonts.set_line_spacing(loaded.system_info.line_spacing);
        fonts.set_resolution_multiplier(crate::engine::native_text_scale(
            u32::try_from(loaded.system_info.screen_width).unwrap_or(0),
            u32::try_from(loaded.system_info.screen_height).unwrap_or(0),
        ));
        let mut prep = Self {
            window_skin: WindowSkin::default(),
            fonts,
            game_fonts: FontLibrary::new(),
            system_fonts: None,
            shadow_textures: Vec::new(),
            font_names: loaded.fonts.names.clone(),
            compat: loaded.system_info.compat,
        };
        let files = loaded.files.as_deref();
        if let Some(files) = files {
            prep.window_skin = load_window_skin(files, &loaded.databases);
            prep.fonts.set_palette(prep.window_skin.text_colors.clone());
            prep.game_fonts = game_font_library(files);
            if loaded.system_info.shadows {
                prep.shadow_textures = load_shadow_textures(files, &loaded.databases);
            }
        }
        (prep, files.is_some())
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
        self.system_fonts = Some(FontLibrary::system_ref);
        self.assign_fonts();
    }

    fn assign_fonts(&mut self) {
        assign_fonts_on_demand(
            &mut self.fonts,
            &self.font_names,
            &self.game_fonts,
            self.system_fonts,
            &self.compat,
        );
    }
}

impl EngineHost {
    /// [`Self::add_game_fonts`] with `fonts` and, off the web, [`Self::use_system_fonts`]: the
    /// same fonts found with the same priority, but matched to the families the game names once.
    /// Each match reads and copies the font files it finds, which is a large part of starting.
    pub fn add_fonts_of_game_and_system(&mut self, fonts: impl IntoIterator<Item = Vec<u8>>) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.system_fonts = Some(FontLibrary::system_ref);
        }
        self.add_game_fonts(fonts);
    }

    /// [`EngineHost::new`] with the skin, the fonts and the shadows already read ([`EnginePrep`]),
    /// so that nothing slow is left to do. `loaded` must be the game `prep` was made for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_prepared(loaded: LoadedGame, prep: EnginePrep) -> Self {
        Self::build(loaded, prep, Box::new(wolf_core::NullAudio))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::*;
    use crate::assets::AssetLoader;
    use crate::files::MemoryFiles;

    /// The blank project's `Data` folder, in memory.
    fn fixture() -> MemoryFiles {
        fn walk(root: &Path, dir: &Path, files: &mut MemoryFiles) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, files);
                } else {
                    let relative = path.strip_prefix(root).unwrap().to_string_lossy();
                    files.insert(&relative, std::fs::read(&path).unwrap());
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        let mut files = MemoryFiles::new();
        walk(&root, &root, &mut files);
        files
    }

    /// What a preparation settled on, for comparing two.
    fn outcome(
        prep: &EnginePrep,
    ) -> (Vec<usize>, Vec<Option<String>>, Option<String>, usize, bool) {
        let slots = 0..wolf_render::FONT_SLOTS;
        (
            prep.fonts.loaded_slots(),
            slots
                .map(|slot| prep.fonts.font_name(slot).map(str::to_owned))
                .collect(),
            prep.fonts.fallback_name().map(str::to_owned),
            prep.game_fonts.len(),
            prep.system_fonts.is_some(),
        )
    }

    /// `new`, `add_game_fonts` and `use_system_fonts` one after the other.
    fn step_by_step(loaded: &LoadedGame, fonts: Vec<Vec<u8>>) -> EnginePrep {
        let mut prep = EnginePrep::new(loaded);
        prep.add_game_fonts(fonts);
        #[cfg(not(target_arch = "wasm32"))]
        prep.use_system_fonts();
        prep
    }

    #[test]
    fn matching_the_fonts_once_settles_on_what_step_by_step_does() {
        let files: Arc<dyn crate::GameFiles> = Arc::new(fixture());
        let loaded = || AssetLoader::load_from(Some(files.clone()));
        let extra = || vec![b"not a font".to_vec()];
        let slots = |host: &EngineHost| {
            let fonts = host.fonts.borrow();
            let names: Vec<_> = fonts
                .loaded_slots()
                .into_iter()
                .map(|slot| (slot, fonts.font_name(slot).map(str::to_owned)))
                .collect();
            (names, fonts.fallback_name().map(str::to_owned))
        };
        let mut apart = EngineHost::new(loaded());
        apart.add_game_fonts(extra());
        #[cfg(not(target_arch = "wasm32"))]
        apart.use_system_fonts();
        let mut at_once = EngineHost::new(loaded());
        at_once.add_fonts_of_game_and_system(extra());
        assert_eq!(slots(&at_once), slots(&apart));
    }

    #[test]
    fn preparing_with_the_fonts_at_once_settles_on_what_step_by_step_does() {
        let files: Arc<dyn crate::GameFiles> = Arc::new(fixture());
        let loaded = AssetLoader::load_from(Some(files));
        // Bytes that are no font add none; a wrapped one is passed over.
        let extra = || vec![b"not a font".to_vec(), b"WOLFX\x00\x01\x02\x03".to_vec()];

        let at_once = EnginePrep::new_with_fonts(&loaded, extra());
        let stepped = step_by_step(&loaded, extra());
        assert_eq!(outcome(&at_once), outcome(&stepped));
        assert_eq!(at_once.shadow_textures.len(), stepped.shadow_textures.len());
        #[cfg(not(target_arch = "wasm32"))]
        assert!(at_once.system_fonts.is_some(), "the host's fonts are used");

        // With no extra font as well, and `new` alone keeps what it was: the game's fonts and
        // not the host's.
        let bare = EnginePrep::new_with_fonts(&loaded, Vec::new());
        assert_eq!(outcome(&bare), outcome(&step_by_step(&loaded, Vec::new())));
        let new_only = EnginePrep::new(&loaded);
        assert!(new_only.system_fonts.is_none());
    }

    #[test]
    fn a_game_without_files_is_prepared_the_same_both_ways() {
        let loaded = AssetLoader::load_from(None);
        assert!(loaded.files.is_none());
        let at_once = EnginePrep::new_with_fonts(&loaded, Vec::new());
        let stepped = step_by_step(&loaded, Vec::new());
        assert_eq!(outcome(&at_once), outcome(&stepped));
        assert!(at_once.shadow_textures.is_empty());
    }
}
