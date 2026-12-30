//! Reads of the running game, most of them for tools and tests.

use std::collections::HashMap;

use wolf_core::{AudioMixer, FogLayer, SYSTEM_WINDOW_ACTIVE, UnsupportedCommand};
use wolf_parsers::WolfTileSet;
use wolf_render::{Camera2D, Color, InlineImages, TapRing, Texture, WindowSkin};

use super::EngineHost;
use crate::Refusal;
use crate::history::MessageHistory;

impl EngineHost {
    /// What the player was told since the game was opened.
    pub fn history(&self) -> &MessageHistory {
        &self.history
    }

    /// Moves what the game said since the last call into the history.
    pub(super) fn collect_history(&mut self) {
        for said in self.events.world.said.take() {
            self.history.record(said);
        }
    }

    /// The Windows host the engine stands for ([`wolf_core::HostLocale`]); Japanese until a front
    /// end sets it.
    pub fn host_locale(&self) -> wolf_core::HostLocale {
        self.events.compat.host_locale
    }

    /// The tile set of the map.
    pub fn tileset(&self) -> &WolfTileSet {
        &self.tileset
    }

    /// The edge of one map tile, in pixels.
    pub fn tile_size(&self) -> u32 {
        self.tile_size
    }

    /// The hero's sheet; `None` while the hero has no graphic.
    pub fn player_texture(&self) -> Option<&Texture> {
        self.player_texture.as_ref()
    }

    /// Character sheets of the map's events, by page `graphic_name`.
    pub fn event_textures(&self) -> &HashMap<String, Texture> {
        &self.event_textures
    }

    /// Shadow images by shadow number, empty when the game casts no shadows.
    pub fn shadow_textures(&self) -> &[Option<Texture>] {
        &self.shadow_textures
    }

    /// The camera that follows the hero over the map.
    pub fn camera(&self) -> &Camera2D {
        &self.camera
    }

    /// Every command events skipped, in the order first met.
    pub fn skipped(&self) -> &[UnsupportedCommand] {
        &self.skipped
    }

    /// Autotile images by autotile number - 1.
    pub fn autotile_textures(&self) -> &[Option<Texture>] {
        &self.autotile_textures
    }

    /// The animation frame drawn for every autotile.
    pub fn autotile_frame(&self) -> u32 {
        self.autotile_frame
    }

    /// The fog layer's scroll state and settings.
    pub fn fog(&self) -> &FogLayer {
        &self.fog
    }

    /// The color the frame is cleared to before the scene is drawn.
    pub fn clear_color(&self) -> Color {
        self.clear_color
    }

    /// Music fades, background sounds and delayed sound effects.
    pub fn mixer(&self) -> &AudioMixer {
        &self.mixer
    }

    /// Images of the pictures shown so far, by file name.
    pub fn picture_textures(&self) -> &HashMap<String, Texture> {
        &self.picture_textures
    }

    /// The message and choice windows' images.
    pub fn window_skin(&self) -> &WindowSkin {
        &self.window_skin
    }

    /// Icon and inline images of the texts shown so far.
    pub fn inline_images(&self) -> &InlineImages {
        &self.inline_images
    }

    /// Ticks one call of [`Self::step`] may run while a probe's key presses are made.
    pub fn set_replay_ticks_per_step(&mut self, ticks: u32) {
        self.replay_ticks_per_step = ticks;
    }

    /// [`Self::player_texture`], to replace.
    pub fn player_texture_mut(&mut self) -> &mut Option<Texture> {
        &mut self.player_texture
    }

    /// [`Self::clear_color`], to replace.
    pub fn clear_color_mut(&mut self) -> &mut Color {
        &mut self.clear_color
    }

    /// [`Self::autotile_textures`], to replace.
    pub fn autotile_textures_mut(&mut self) -> &mut Vec<Option<Texture>> {
        &mut self.autotile_textures
    }

    /// [`Self::event_textures`], to replace.
    pub fn event_textures_mut(&mut self) -> &mut HashMap<String, Texture> {
        &mut self.event_textures
    }

    /// [`Self::picture_textures`], to replace.
    pub fn picture_textures_mut(&mut self) -> &mut HashMap<String, Texture> {
        &mut self.picture_textures
    }

    /// [`Self::window_skin`], to replace images of.
    pub fn window_skin_mut(&mut self) -> &mut WindowSkin {
        &mut self.window_skin
    }

    /// [`Self::tap_ring`], to replace.
    pub fn tap_ring_mut(&mut self) -> &mut Option<TapRing> {
        &mut self.tap_ring
    }

    /// The pulse on the tile the last tap sent the hero to.
    pub fn tap_ring(&self) -> Option<&TapRing> {
        self.tap_ring.as_ref()
    }

    /// Why the engine stopped the game on its own, if it did ([`Self::should_exit`] is set
    /// with it). The front end tells the player.
    pub fn halted_by(&self) -> Option<Refusal> {
        self.halted_by
    }

    /// What system variable 111 "Window Active?" holds.
    pub(super) fn window_active(&self) -> bool {
        self.system_var(SYSTEM_WINDOW_ACTIVE) != 0
    }
}
