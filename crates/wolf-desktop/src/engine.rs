//! Window-independent game runner: simulation tick and frame rendering.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use wolf_core::audio::{map_bgm, map_bgm_number};
use wolf_core::event::UNKNOWN_MAP_ID;
use wolf_core::interpreter::TRANSFER_TARGET_HERO;
use wolf_core::picture::{Metrics, PictureMetrics, PictureSource};
use wolf_core::{
    AudioEngine, AudioMixer, BgmTrack, Direction, EventRunner, ExpandedText, InputSnapshot,
    InterpreterSignal, MapCollision, NullAudio, Player, SYSTEM_WINDOW_ACTIVE, SaveFiles, Saves,
    StepUnit, StringHost, StringServices, TextInputAnswer, UnsupportedCommand,
};
use wolf_parsers::{WolfMap, WolfTileSet};
use wolf_render::{
    Camera2D, Color, FrameBuffer, RenderEntity, Scene, Texture, TileMapView, apply_map_zoom,
    apply_rule_transition, apply_screen_flash, apply_screen_tone, apply_transition, event_entities,
    render_choices, render_dialog, render_pictures, render_scene, render_text_entry,
};

use crate::asset_loader::{AssetLoader, LoadedGame, MapAssets, load_picture_texture};
use crate::text_entry::{EntryKey, TextEntry};

/// Simulation ticks each autotile animation frame is shown for.
pub const TICKS_PER_AUTOTILE_FRAME: u32 = 16;
/// Ticks the message window's continue marker stays shown, then hidden.
pub const TICKS_PER_INDICATOR_BLINK: u64 = 30;

/// Why a map transfer was not carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferError {
    /// The game runs on synthetic assets, with no maps to load.
    NoDataDirectory,
    /// Map `map_id` could not be resolved, read or parsed.
    MapNotFound { map_id: u32 },
    /// `(x, y)` lies outside the destination map.
    OutOfBounds { map_id: u32, x: i32, y: i32 },
}

/// Command 122's text files, under the game folder (the parent of `Data`;
/// event paths read `Data/...`). No speech: the speech command leaves its
/// text.
struct DesktopFiles {
    game_dir: PathBuf,
}

impl DesktopFiles {
    fn path(&self, file: &str) -> PathBuf {
        self.game_dir.join(file.replace('\\', "/"))
    }
}

/// Save files (commands 220..222) under the game folder: a name that is
/// absolute, names a drive (`:`) or steps up (`..`) is refused.
impl SaveFiles for DesktopFiles {
    fn read(&self, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.save_path(file)?).ok()
    }

    fn write(&self, file: &str, bytes: &[u8]) -> bool {
        let Some(path) = self.save_path(file) else {
            return false;
        };
        path.parent()
            .is_none_or(|dir| std::fs::create_dir_all(dir).is_ok())
            && std::fs::write(path, bytes).is_ok()
    }
}

impl DesktopFiles {
    fn save_path(&self, file: &str) -> Option<PathBuf> {
        let relative = PathBuf::from(file.replace('\\', "/"));
        let inside = !file.contains(':')
            && relative
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)));
        inside.then(|| self.game_dir.join(relative))
    }
}

impl StringHost for DesktopFiles {
    fn read_file(&self, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(file)).ok()
    }

    fn write_file(&self, file: &str, bytes: &[u8]) -> bool {
        std::fs::write(self.path(file), bytes).is_ok()
    }
}

/// Picture sizes for command 124: images read from the game's `Data`
/// folder (once each), text laid out as the renderer draws it.
struct DesktopMetrics {
    data_dir: Option<PathBuf>,
    image_sizes: RefCell<HashMap<String, Option<(u32, u32)>>>,
}

impl PictureMetrics for DesktopMetrics {
    fn image_size(&self, file: &str) -> Option<(u32, u32)> {
        if let Some(&size) = self.image_sizes.borrow().get(file) {
            return size;
        }
        let size = self
            .data_dir
            .as_deref()
            .and_then(|dir| load_picture_texture(dir, file))
            .map(|texture| (texture.width, texture.height));
        self.image_sizes.borrow_mut().insert(file.to_owned(), size);
        size
    }

    fn text_size(&self, text: &ExpandedText) -> (u32, u32) {
        wolf_render::picture::text_size(text)
    }
}

/// All game state of the vertical slice. Hosts set [`EngineHost::input`],
/// call [`EngineHost::step`] at the fixed tick rate, and present
/// [`EngineHost::framebuffer`] after [`EngineHost::render`].
pub struct EngineHost {
    pub player: Player,
    pub map: WolfMap,
    pub tileset: WolfTileSet,
    pub base_texture: Texture,
    /// Autotile images by autotile number - 1.
    pub autotile_textures: Vec<Option<Texture>>,
    /// Animation frame drawn for every autotile: advances once every
    /// [`TICKS_PER_AUTOTILE_FRAME`] ticks of [`EngineHost::tick_count`].
    pub autotile_frame: u32,
    /// Simulation ticks run by [`EngineHost::step`], wrapping on overflow.
    pub tick_count: u64,
    pub player_texture: Texture,
    /// The party leader's sprite file the player texture was loaded from
    /// (command 270); empty until events set one.
    leader_sprite: String,
    /// Character sheets of the map's events, by page `graphic_name`.
    pub event_textures: HashMap<String, Texture>,
    pub camera: Camera2D,
    /// The frame at the game's logical resolution.
    pub framebuffer: FrameBuffer,
    /// Input applied on the next [`EngineHost::step`].
    pub input: InputSnapshot,
    pub tile_size: u32,
    pub clear_color: Color,
    /// Map events started by the player, and the one running.
    pub events: EventRunner,
    /// Where maps are loaded from on a transfer; `None` for a synthetic game.
    pub data_dir: Option<PathBuf>,
    /// Plays sound effects and music; silent ([`NullAudio`]) until a host
    /// installs a backend with [`EngineHost::set_audio`].
    pub audio: Box<dyn AudioEngine>,
    /// Times music fades, background sounds and delayed sound effects
    /// (command 140, map music) for [`Self::audio`].
    pub mixer: AudioMixer,
    /// Images of the pictures shown so far, by file name.
    pub picture_textures: HashMap<String, Texture>,
    /// Picture files that failed to load, so they are tried once.
    missing_pictures: HashSet<String>,
    /// Every command events skipped, in the order first met; each is also
    /// logged once to stderr.
    pub skipped: Vec<UnsupportedCommand>,
    /// The frame shown when command 161 froze the screen: shown
    /// while frozen, then laid over the scene while command 162 fades it.
    frozen_frame: Option<FrameBuffer>,
    /// Rule images of command 160 by file, `None` for files that failed to
    /// load (tried once; the transition is then a crossfade).
    transition_images: HashMap<String, Option<Texture>>,
    /// What a keyboard input (command 122 source 3) gets without the input
    /// box ([`Self::interactive_text_input`] off, as in headless runs): this
    /// text, or a cancel when `None` (the default).
    pub text_input_answer: Option<String>,
    /// Whether keyboard inputs open [`Self::text_entry`] and wait for the
    /// player (the windowed host) instead of [`Self::text_input_answer`].
    pub interactive_text_input: bool,
    /// The input box while a keyboard input waits on the player.
    pub text_entry: Option<TextEntry>,
    /// The game's "Default Character Movement Unit" (Game.dat settings
    /// byte 8), run only after [`Self::use_game_step_unit`].
    game_step_unit: StepUnit,
}

impl EngineHost {
    /// Places the player at `loaded.player_start` and aims the camera at it.
    pub fn new(loaded: LoadedGame) -> Self {
        let player = Player::new(loaded.player_start.0, loaded.player_start.1);
        let mut host = Self {
            player,
            map: loaded.map,
            tileset: loaded.tileset,
            base_texture: loaded.base_texture,
            autotile_textures: loaded.autotile_textures,
            autotile_frame: 0,
            tick_count: 0,
            player_texture: loaded.player_texture,
            leader_sprite: String::new(),
            event_textures: loaded.event_textures,
            camera: Camera2D::new(loaded.resolution_width, loaded.resolution_height),
            framebuffer: FrameBuffer::new(loaded.resolution_width, loaded.resolution_height),
            input: InputSnapshot::default(),
            tile_size: loaded.tile_size,
            clear_color: Color::BLACK,
            events: EventRunner::new(),
            data_dir: loaded.data_dir,
            audio: Box::new(NullAudio),
            mixer: AudioMixer::new(),
            picture_textures: HashMap::new(),
            missing_pictures: HashSet::new(),
            skipped: Vec::new(),
            text_input_answer: None,
            interactive_text_input: false,
            text_entry: None,
            game_step_unit: loaded.system_info.step_unit(),
            frozen_frame: None,
            transition_images: HashMap::new(),
        };
        host.events.map_id = loaded.map_id.unwrap_or(UNKNOWN_MAP_ID);
        loaded.system_info.apply(&mut host.events.world.variables);
        host.events.hero_full_hitbox = loaded.system_info.hero_full_hitbox;
        host.events.character_settings = loaded.system_info.character_settings;
        host.events.world.zero_volume_is_full = loaded.system_info.zero_volume_is_full;
        host.events.world.databases = loaded.databases;
        host.events.world.common_events = loaded.common_events;
        host.events.world.metrics = Metrics::new(Rc::new(DesktopMetrics {
            data_dir: host.data_dir.clone(),
            image_sizes: RefCell::new(HashMap::new()),
        }));
        if let Some(game_dir) = host.data_dir.as_deref().and_then(Path::parent) {
            let files = Rc::new(DesktopFiles {
                game_dir: game_dir.to_path_buf(),
            });
            host.events.world.strings = StringServices::new(files.clone());
            host.events.world.saves = Saves::new(files);
        }
        host.events.reset_actors(&host.map.events);
        if let Some(map_id) = loaded.map_id
            && let Some(bgm) = map_bgm(&host.events.world.databases, map_id)
        {
            let number = map_bgm_number(&host.events.world.databases, map_id);
            host.events.world.set_playing_bgm(number, &bgm.file);
            host.mixer.play_bgm_now(host.audio.as_ref(), bgm);
        }
        host.update_camera();
        host
    }

    /// Advances the simulation by one tick: autotile animation clock, map
    /// events or player movement (see [`EventRunner::tick`]), hero transfers,
    /// then camera.
    pub fn step(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        // Keeping the low 32 bits is harmless: the renderer wraps the frame
        // at each image's frame count.
        #[allow(clippy::cast_possible_truncation)]
        let frame = (self.tick_count / u64::from(TICKS_PER_AUTOTILE_FRAME)) as u32;
        self.autotile_frame = frame;
        let world = MapCollision::new(&self.map, &self.tileset);
        // The input box takes the keys while it is open.
        let input = if self.text_entry.is_some() {
            InputSnapshot::default()
        } else {
            self.input
        };
        let signal = self
            .events
            .tick(&mut self.player, &input, &self.map.events, &world);
        match signal {
            Some(InterpreterSignal::MapTransfer {
                target: TRANSFER_TARGET_HERO,
                map_id,
                x,
                y,
                ..
            }) => {
                if let Err(error) = self.transfer(map_id, x, y) {
                    eprintln!("warning: map transfer skipped: {error:?}");
                }
            }
            // Command 220 loaded a save: the hero goes where it was saved.
            Some(InterpreterSignal::GameLoaded {
                map_id,
                x,
                y,
                direction,
            }) => {
                if let Err(error) = self.transfer(map_id, x, y) {
                    eprintln!("warning: loaded position skipped: {error:?}");
                }
                if let Some(facing) = Direction::from_numpad(direction) {
                    self.player.facing = facing;
                }
            }
            _ => {}
        }
        self.answer_text_input();
        for sound in self.events.take_sounds() {
            self.mixer.play_sound(sound);
        }
        for request in std::mem::take(&mut self.events.world.audio_requests) {
            self.mixer.request(self.audio.as_ref(), request);
        }
        // The sound object's frame, after the events.
        self.mixer.tick(self.audio.as_ref());
        self.capture_frozen_frame();
        self.load_transition_image();
        self.load_leader_sprite();
        for command in self.events.take_unsupported() {
            eprintln!("warning: skipped {}", self.describe(&command));
            self.skipped.push(command);
        }
        self.load_picture_textures();
        self.update_camera();
    }

    /// `command` with where it is: the common event's name, or the map
    /// event.
    pub fn describe(&self, command: &UnsupportedCommand) -> String {
        let place = match command.common_event {
            Some(id) => {
                let name = self.events.world.common_events.get(id);
                format!(
                    "common event {id} \"{}\"",
                    name.map_or("?", |c| c.name.as_str())
                )
            }
            None => format!(
                "map {} event {}",
                command.scope.map_id, command.scope.event_id
            ),
        };
        format!(
            "command {} {:?} at line {} of {place}",
            command.opcode, command.int_args, command.index
        )
    }

    /// Moves the characters in the game's own unit: half tiles
    /// when Game.dat settings byte 8 is not 1, as in the Sample Game. The
    /// engine moves whole tiles until this is called.
    pub fn use_game_step_unit(&mut self) {
        self.events.step_unit = self.game_step_unit;
    }

    /// Answers a keyboard input the events wait on: through the input box
    /// when [`Self::interactive_text_input`], else with
    /// [`Self::text_input_answer`] at once.
    fn answer_text_input(&mut self) {
        let Some(request) = self.events.world.text_input.request() else {
            self.text_entry = None;
            return;
        };
        if !self.interactive_text_input {
            let answer = self
                .text_input_answer
                .clone()
                .map_or(TextInputAnswer::Cancelled, TextInputAnswer::Entered);
            self.events.world.text_input.answer(answer);
            return;
        }
        let entry = self
            .text_entry
            .get_or_insert_with(|| TextEntry::new(request));
        self.events.world.text_input.set_typed(entry.text());
    }

    /// A key or typed text for the open input box; ignored without one.
    /// Enter answers the input with the text, Escape cancels it when the
    /// command allows (flag `0x1000`).
    pub fn text_entry_key(&mut self, key: EntryKey) {
        let Some(entry) = self.text_entry.as_mut() else {
            return;
        };
        let answer = entry.apply(key);
        self.events.world.text_input.set_typed(entry.text());
        if let Some(answer) = answer {
            self.events.world.text_input.answer(answer);
            self.text_entry = None;
        }
    }

    /// Loads the rule image command 160 chose (Game.exe loads it with the
    /// command), once per file.
    fn load_transition_image(&mut self) {
        let world = &self.events.world;
        let rows = [
            world.transition.image,
            world.screen_transition.overlay().and_then(|o| o.image),
        ];
        let Some(dir) = self.data_dir.as_deref() else {
            return;
        };
        for file in rows
            .into_iter()
            .flatten()
            .filter_map(|row| world.transition_image_file(row))
        {
            if let std::collections::hash_map::Entry::Vacant(slot) =
                self.transition_images.entry(file)
            {
                let texture = load_picture_texture(dir, slot.key());
                if texture.is_none() {
                    eprintln!("warning: transition image {:?} not found", slot.key());
                }
                slot.insert(texture);
            }
        }
    }

    /// Keeps the frame last drawn when the screen freezes (Game.exe copies
    /// the screen), until the transition that follows ends.
    fn capture_frozen_frame(&mut self) {
        let screen = &self.events.world.screen_transition;
        if !screen.frozen && !screen.is_running() {
            self.frozen_frame = None;
        } else if self.frozen_frame.is_none() {
            self.frozen_frame = Some(self.framebuffer.clone());
        }
    }

    /// Draws the player with the party leader's sprite (command 270) when
    /// events change it. An empty leader slot (between "Erase All Members"
    /// and the next insert) keeps the current sprite.
    fn load_leader_sprite(&mut self) {
        let leader = self.events.world.party.leader();
        if leader.is_empty() || leader == self.leader_sprite {
            return;
        }
        self.leader_sprite = leader.to_owned();
        let Some(dir) = self.data_dir.as_deref() else {
            return;
        };
        match load_picture_texture(dir, leader) {
            Some(texture) => self.player_texture = texture,
            None => eprintln!("warning: leader sprite {leader:?} not found"),
        }
    }

    /// Loads the image of every shown picture not loaded yet.
    fn load_picture_textures(&mut self) {
        let Some(dir) = self.data_dir.as_deref() else {
            return;
        };
        for (_, picture) in self.events.world.pictures.iter() {
            // Game.exe draws these names of windows itself.
            if let PictureSource::Window { file, .. } = &picture.source
                && wolf_render::picture::shape(file).is_some()
            {
                continue;
            }
            let Some(file) = picture.source.file() else {
                continue;
            };
            if self.picture_textures.contains_key(file) || self.missing_pictures.contains(file) {
                continue;
            }
            match load_picture_texture(dir, file) {
                Some(texture) => {
                    self.picture_textures.insert(file.to_owned(), texture);
                }
                None => {
                    eprintln!("warning: picture {file:?} not found");
                    self.missing_pictures.insert(file.to_owned());
                }
            }
        }
    }

    /// Moves the player to `(x, y)` on map `map_id`, loading the map with its
    /// tileset and images from [`Self::data_dir`]. On error nothing changes.
    pub fn transfer(&mut self, map_id: u32, x: i32, y: i32) -> Result<(), TransferError> {
        let dir = self
            .data_dir
            .as_deref()
            .ok_or(TransferError::NoDataDirectory)?;
        let map = AssetLoader::load_map_by_id(dir, map_id)
            .ok_or(TransferError::MapNotFound { map_id })?;
        let inside = |pos: i32, len: u32| u32::try_from(pos).is_ok_and(|pos| pos < len);
        if !inside(x, map.width) || !inside(y, map.height) {
            return Err(TransferError::OutOfBounds { map_id, x, y });
        }
        let MapAssets {
            tileset,
            base_texture,
            autotile_textures,
            event_textures,
        } = AssetLoader::load_map_assets(dir, &map, &mut Vec::new());
        self.map = map;
        self.tileset = tileset;
        self.base_texture = base_texture;
        self.autotile_textures = autotile_textures;
        self.event_textures = event_textures;
        self.events.map_id = map_id;
        self.events.reset_actors(&self.map.events);
        let number = map_bgm_number(&self.events.world.databases, map_id);
        self.change_bgm(map_bgm(&self.events.world.databases, map_id), number);
        self.player.warp(x, y);
        self.update_camera();
        Ok(())
    }

    /// Installs `audio` and starts the current map's music on it.
    pub fn set_audio(&mut self, audio: Box<dyn AudioEngine>) {
        self.audio = audio;
        if let Some(bgm) = self.mixer.bgm() {
            self.audio.play_bgm(bgm);
        }
    }

    /// Sets system variable 111 "Window Active?", which events cannot write.
    pub fn set_window_active(&mut self, active: bool) {
        self.events
            .world
            .variables
            .system
            .insert(SYSTEM_WINDOW_ACTIVE, i32::from(active));
    }

    /// Switches to `bgm` (BGM list row `number`, if from the list) unless it
    /// is already playing; `None` (a map that names no music) keeps the
    /// current track.
    fn change_bgm(&mut self, bgm: Option<BgmTrack>, number: Option<i32>) {
        let Some(bgm) = bgm else {
            return;
        };
        if self.mixer.bgm() != Some(&bgm) {
            self.events.world.set_playing_bgm(number, &bgm.file);
            self.mixer.play_bgm_now(self.audio.as_ref(), bgm);
        }
    }

    /// Composites the current state into [`EngineHost::framebuffer`]: the
    /// map's events as shown by their active page, and the player, which is
    /// drawn over events on its own row, zoomed and toned; then the
    /// pictures, in ascending ID; then the screen flash (command 151 bit
    /// 24); then the message and choice windows, if any.
    pub fn render(&mut self) {
        // A frozen screen is not drawn: the frame kept shows.
        if self.events.world.screen_transition.frozen
            && let Some(frozen) = &self.frozen_frame
        {
            self.framebuffer.clone_from(frozen);
            return;
        }
        let events = &self.events;
        let mut entities = event_entities(
            &self.map.events,
            &self.events.actors,
            |event| events.shown_page_index(event),
            &self.event_textures,
            self.tile_size,
            self.tick_count,
        );
        entities.push(RenderEntity::player(
            &self.player,
            &self.player_texture,
            self.tile_size,
        ));
        let scene = Scene {
            tilemap: TileMapView {
                map: &self.map,
                tileset: &self.tileset,
                texture: &self.base_texture,
                autotile_textures: &self.autotile_textures,
                autotile_frame: self.autotile_frame,
                tile_size: self.tile_size,
            },
            entities: &entities,
        };
        render_scene(
            &mut self.framebuffer,
            &self.camera,
            &scene,
            self.clear_color,
        );
        let zoom = &self.events.world.map_zoom;
        apply_map_zoom(&mut self.framebuffer, zoom.center(), zoom.percent());
        apply_screen_tone(
            &mut self.framebuffer,
            self.events.world.screen_tone.offsets(),
        );
        #[allow(clippy::cast_possible_truncation)]
        let scroll = (self.camera.x as i32, self.camera.y as i32);
        render_pictures(
            &mut self.framebuffer,
            &self.events.world.pictures,
            &self.picture_textures,
            scroll,
        );
        if let Some((color, alpha)) = self.events.world.screen_tone.flash_overlay() {
            apply_screen_flash(&mut self.framebuffer, color, alpha);
        }
        // Command 162: the frozen frame fades out over the
        // scene, evenly or through command 160's rule image.
        if let (Some(overlay), Some(frozen)) = (
            self.events.world.screen_transition.overlay(),
            &self.frozen_frame,
        ) {
            let images = &self.transition_images;
            let rule = overlay
                .image
                .and_then(|row| self.events.world.transition_image_file(row))
                .and_then(|file| images.get(&file)?.as_ref());
            match rule {
                Some(rule) => {
                    apply_rule_transition(&mut self.framebuffer, frozen, rule, overlay.alpha);
                }
                None => apply_transition(&mut self.framebuffer, frozen, overlay.alpha),
            }
        }
        let message = self.events.message();
        let choices = self.events.interpreter.choices();
        if let Some(text) = message {
            // The continue marker only blinks while the message waits alone.
            let blink = (self.tick_count / TICKS_PER_INDICATOR_BLINK).is_multiple_of(2);
            render_dialog(&mut self.framebuffer, text, blink && choices.is_none());
        }
        if let Some(prompt) = choices {
            render_choices(
                &mut self.framebuffer,
                &prompt.options,
                prompt.cursor,
                message,
            );
        }
        if let Some(entry) = &self.text_entry {
            let hint = if entry.is_cancellable() {
                "Enter: OK  Esc: Cancel"
            } else {
                "Enter: OK"
            };
            let blink = (self.tick_count / TICKS_PER_INDICATOR_BLINK).is_multiple_of(2);
            render_text_entry(
                &mut self.framebuffer,
                hint,
                entry.text(),
                entry.cursor(),
                blink,
            );
        }
    }

    /// Centers the camera on the middle of the player's tile.
    fn update_camera(&mut self) {
        let tile = self.tile_size as f32;
        let (x, y) = self.player.render_position(tile);
        self.camera.update(
            x + tile / 2.0,
            y + tile / 2.0,
            self.map.width as f32 * tile,
            self.map.height as f32 * tile,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asset_loader::{AssetLoader, SYNTHETIC_STAR_CELL};
    use pretty_assertions::assert_eq;
    use wolf_core::{CollisionWorld, DEFAULT_WALK_TICKS, Direction};
    use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
    use wolf_parsers::{EventCommand, WolfString};

    fn synthetic_host() -> EngineHost {
        EngineHost::new(AssetLoader::load_from(None))
    }

    /// A synthetic host on a 40 x 30 map, larger than the 320 x 240 viewport.
    fn scrolling_host() -> EngineHost {
        let mut game = AssetLoader::load_from(None);
        game.map = AssetLoader::create_synthetic_map(40, 30);
        game.player_start = (20, 15);
        EngineHost::new(game)
    }

    fn walk(host: &mut EngineHost, direction: Direction, ticks: u8) {
        host.input = InputSnapshot {
            up: direction == Direction::Up,
            down: direction == Direction::Down,
            left: direction == Direction::Left,
            right: direction == Direction::Right,
            ..InputSnapshot::default()
        };
        for _ in 0..ticks {
            host.step();
        }
        host.input = InputSnapshot::default();
    }

    #[test]
    fn starts_at_the_map_center() {
        let host = synthetic_host();
        assert_eq!((host.player.tile_x, host.player.tile_y), (10, 7));
        assert_eq!(
            (host.framebuffer.width, host.framebuffer.height),
            (320, 240)
        );
    }

    #[test]
    fn walks_one_tile_in_eight_ticks() {
        let mut host = synthetic_host();
        walk(&mut host, Direction::Right, DEFAULT_WALK_TICKS);
        assert!(host.player.is_moving);
        assert_eq!(host.player.tile_x, 10);
        host.step(); // released: the step completes
        assert!(!host.player.is_moving);
        assert_eq!((host.player.tile_x, host.player.tile_y), (11, 7));
        assert_eq!(host.player.facing, Direction::Right);
    }

    #[test]
    fn walls_stop_the_player() {
        let mut host = synthetic_host();
        walk(&mut host, Direction::Left, 200);
        host.step();
        assert_eq!(host.player.tile_x, 1, "stopped by the perimeter wall");
    }

    #[test]
    fn camera_tracks_the_player() {
        let mut host = scrolling_host();
        // Player at (20, 15): its tile center (328, 248) is the viewport center.
        assert_eq!((host.camera.x, host.camera.y), (168.0, 128.0));
        // The first tick starts the step; four more reach its halfway point.
        walk(&mut host, Direction::Right, 5);
        assert_eq!(host.camera.x, 168.0 + 8.0, "follows mid-step");
        // Four more complete it (and chain the next step while still held).
        walk(&mut host, Direction::Right, 4);
        assert_eq!(host.player.tile_x, 21);
        assert_eq!(host.camera.x, 168.0 + 16.0);
        // Clamped at the map's left edge.
        walk(&mut host, Direction::Left, 255);
        assert_eq!(host.camera.x, 0.0);
    }

    #[test]
    fn camera_stays_put_when_the_map_fits() {
        let mut host = synthetic_host();
        walk(&mut host, Direction::Right, 24);
        assert_eq!((host.camera.x, host.camera.y), (0.0, 0.0));
    }

    #[test]
    fn autotile_frame_advances_every_sixteen_ticks() {
        let mut host = synthetic_host();
        assert_eq!((host.tick_count, host.autotile_frame), (0, 0));
        for _ in 0..TICKS_PER_AUTOTILE_FRAME - 1 {
            host.step();
        }
        assert_eq!(host.autotile_frame, 0, "after 15 steps");
        host.step();
        assert_eq!((host.tick_count, host.autotile_frame), (16, 1));
        for _ in 0..TICKS_PER_AUTOTILE_FRAME {
            host.step();
        }
        assert_eq!((host.tick_count, host.autotile_frame), (32, 2));
    }

    #[test]
    fn renders_autotiles_from_their_images() {
        let mut host = synthetic_host();
        assert!(host.autotile_textures.iter().all(Option::is_none));
        // Autotile 1, solid center, at (2, 2) on the ground layer; its image
        // is one 16 x 80 frame of magenta.
        let magenta = Color::rgb(255, 0, 255);
        let image = Texture::from_rgba(16, 80, vec![magenta; 16 * 80]).unwrap();
        host.autotile_textures[0] = Some(image);
        let cell = 2 * host.map.width as usize + 2;
        host.map.tiles[cell] = 2 * wolf_core::collision::AUTOTILE_ID_BASE + 4444;
        host.render();
        for (x, y) in [(32, 32), (40, 40), (47, 47)] {
            assert_eq!(
                host.framebuffer.get_pixel(x, y),
                Some(magenta),
                "({x}, {y})"
            );
        }
        // Neighbouring grass is untouched.
        assert_eq!(
            host.framebuffer.get_pixel(48 + 8, 40),
            Some(Color::rgb(34, 139, 34))
        );
    }

    /// Page 0 of an event at tile `(x, y)` showing `graphic_name`, or base
    /// tile `graphic_tile_id` when the name is empty.
    fn add_event(host: &mut EngineHost, x: i32, y: i32, graphic_tile_id: i32, graphic_name: &str) {
        let page = WolfEventPage {
            graphic_tile_id,
            graphic_name: WolfString::new(graphic_name),
            direction: 2,
            frame: 1,
            opacity: 255,
            render_mode: 0,
            trigger_type: 0,
            condition_operators: [0x20; 4],
            condition_variables: [0; 4],
            condition_values: [0; 4],
            movement_settings: [3; 3],
            move_type: 0,
            flags: 0x23,
            route_flags: 0,
            route: Vec::new(),
            commands: Vec::new(),
            shadow_graphic: 0,
            contact_width: 0,
            contact_height: 0,
            extra_settings: Vec::new(),
        };
        let id = u32::try_from(host.map.events.len()).unwrap();
        host.map.events.push(WolfMapEvent {
            id,
            name: WolfString::new("event"),
            x,
            y,
            pages: vec![page],
        });
    }

    #[test]
    fn renders_events_depth_sorted_with_the_player() {
        let mut host = synthetic_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        // A 16 x 32 NPC one row below the player: its head covers the
        // player's tile. A tile event (sand, tile 7) left of the player, and
        // an invisible trigger right of it.
        let npc = Color::rgb(1, 2, 3);
        let sheet = Texture::from_rgba(48, 128, vec![npc; 48 * 128]).unwrap();
        host.event_textures
            .insert("CharaChip/Npc.png".to_owned(), sheet);
        add_event(&mut host, px, py + 1, -1, "CharaChip/Npc.png");
        add_event(&mut host, px - 1, py, 7, "");
        add_event(&mut host, px + 1, py, -1, "");
        add_event(&mut host, px, py - 3, -1, "CharaChip/NotLoaded.png");
        host.render();
        let fb = &host.framebuffer;
        let tile = |tx: i32, ty: i32| {
            let center = |t: i32| u32::try_from(t).unwrap() * 16 + 8;
            fb.get_pixel(center(tx), center(ty)).unwrap()
        };
        assert_eq!(tile(px, py), npc, "the lower NPC is drawn over the player");
        assert_eq!(tile(px, py + 1), npc);
        assert_eq!(tile(px - 1, py), Color::rgb(245, 245, 220));
        let grass = Color::rgb(34, 139, 34);
        assert_eq!((tile(px + 1, py), tile(px, py - 3)), (grass, grass));

        // With the NPC moved one row above the player, the player's 24 x 32
        // sprite reaches into the NPC's tile and is drawn in front of it.
        host.map.events[0].y = py - 1;
        host.render();
        let (x, y) = (
            u32::try_from(px).unwrap() * 16,
            u32::try_from(py).unwrap() * 16,
        );
        let fb = &host.framebuffer;
        assert_eq!(fb.get_pixel(x + 8, y - 4), Some(Color::rgb(0, 120, 215)));
        assert_eq!(fb.get_pixel(x + 8, y - 12), Some(npc));
    }

    #[test]
    fn renders_a_non_empty_frame() {
        let mut host = synthetic_host();
        host.render();
        let fb = &host.framebuffer;
        assert!(fb.pixels.iter().any(|&c| c != host.clear_color));
        // Grass inside tile (1, 1), a wall in tile (0, 0).
        assert_eq!(fb.get_pixel(24, 24), Some(Color::rgb(34, 139, 34)));
        assert_eq!(fb.get_pixel(8, 8), Some(Color::rgb(105, 105, 105)));
        // The player's body (facing down: blue) is drawn on its tile.
        let (px, py) = (10 * 16 + 8, 7 * 16 + 8);
        assert_eq!(fb.get_pixel(px, py), Some(Color::rgb(0, 120, 215)));
        // The canopy blends translucent gold over the grass.
        let (sx, sy) = SYNTHETIC_STAR_CELL;
        let canopy = fb.get_pixel(sx * 16 + 8, sy * 16 + 8).unwrap();
        assert_ne!(canopy, Color::rgb(34, 139, 34));
        assert_eq!(canopy.a, 255);
    }

    fn message_command(text: &str) -> EventCommand {
        EventCommand {
            command_type: 101,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: vec![WolfString::new(text)],
            route: None,
        }
    }

    fn transfer_command(map_id: i32, x: i32, y: i32) -> EventCommand {
        EventCommand {
            command_type: 130,
            int_args: vec![-1, x, y, map_id, 0],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    /// Adds an invisible event at `(x, y)` running `commands` on `trigger_type`.
    fn add_script(
        host: &mut EngineHost,
        x: i32,
        y: i32,
        trigger_type: u8,
        commands: Vec<EventCommand>,
    ) {
        add_event(host, x, y, -1, "");
        let page = &mut host.map.events.last_mut().unwrap().pages[0];
        page.trigger_type = trigger_type;
        page.commands = commands;
    }

    fn press_action(host: &mut EngineHost) {
        host.input = InputSnapshot {
            action: true,
            ..InputSnapshot::default()
        };
        host.step();
        host.input = InputSnapshot::default();
        host.step();
    }

    fn fixture_host() -> EngineHost {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../wolf-parsers/tests/fixtures/blank_project/Data");
        EngineHost::new(AssetLoader::load_from(Some(&dir)))
    }

    #[test]
    fn keyboard_input_box_takes_typed_text() {
        // SampleMapA event 7 line 38's form: `[S0, 0x1003, 30]`, then a
        // message showing the string.
        let mut host = synthetic_host();
        host.interactive_text_input = true;
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        let input = EventCommand {
            command_type: 122,
            int_args: vec![3_000_000, 0x1003, 30],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        add_script(
            &mut host,
            px,
            py + 1,
            0,
            vec![input, message_command("\\s[0]")],
        );
        host.map.events.last_mut().unwrap().pages[0].graphic_tile_id = 0;
        press_action(&mut host);
        assert!(host.text_entry.is_some(), "the box opened");
        // The box takes the keys: held arrows do not walk the hero.
        host.input = InputSnapshot {
            left: true,
            ..InputSnapshot::default()
        };
        host.text_entry_key(EntryKey::Text("Taro".to_owned()));
        for _ in 0..20 {
            host.step();
        }
        assert_eq!((host.player.tile_x, host.player.tile_y), (px, py));
        assert_eq!(
            host.events.world.variables.system_string(68),
            "Taro",
            "system string 68 mirrors the box"
        );
        host.render();
        let line_y = host.framebuffer.height - 4 - (2 * 10 + 12) + 6 + 10 + 3;
        assert_eq!(
            host.framebuffer.get_pixel(4 + 6 + 4 * 8, line_y),
            Some(wolf_render::dialog::DIALOG_TEXT),
            "the cursor after \"Taro\""
        );
        host.input = InputSnapshot::default();
        // Flag 0x1000: Escape would cancel; Enter answers.
        assert!(
            host.text_entry
                .as_ref()
                .is_some_and(TextEntry::is_cancellable)
        );
        host.text_entry_key(EntryKey::Submit);
        assert!(host.text_entry.is_none());
        host.step();
        assert_eq!(host.events.message(), Some("Taro"));
    }

    #[test]
    fn talking_to_an_npc_shows_its_messages() {
        let mut host = synthetic_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        let script = vec![message_command("@3\nYuichi\n  Hi!"), message_command("Bye")];
        add_script(&mut host, px, py + 1, 0, script);
        // A visible NPC: an invisible event on open ground is only reached
        // by standing on it.
        host.map.events.last_mut().unwrap().pages[0].graphic_tile_id = 0;

        press_action(&mut host);
        assert_eq!(host.events.message(), Some("Yuichi\n  Hi!"));
        host.render();
        let border = host.framebuffer.get_pixel(4, 194);
        assert_eq!(border, Some(wolf_render::dialog::DIALOG_BORDER));

        // Movement is locked while the message is up.
        walk(&mut host, Direction::Right, 20);
        assert_eq!((host.player.tile_x, host.player.tile_y), (px, py));
        assert_eq!(host.player.facing, Direction::Down);

        press_action(&mut host);
        assert_eq!(host.events.message(), Some("Bye"));
        press_action(&mut host);
        assert_eq!(host.events.message(), None);
        assert!(!host.events.is_busy());
        // Free to walk again.
        walk(&mut host, Direction::Right, DEFAULT_WALK_TICKS);
        host.step();
        assert_eq!(host.player.tile_x, px + 1);
    }

    #[test]
    fn transfers_load_the_destination_map() {
        let mut host = fixture_host();
        assert_eq!(host.transfer(0, 3, 4), Ok(()));
        assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
        assert_eq!((host.map.width, host.map.height), (20, 15));
        // Failures leave everything as it was.
        let errors = [
            (
                host.transfer(0, 20, 0),
                TransferError::OutOfBounds {
                    map_id: 0,
                    x: 20,
                    y: 0,
                },
            ),
            (
                host.transfer(0, 0, -1),
                TransferError::OutOfBounds {
                    map_id: 0,
                    x: 0,
                    y: -1,
                },
            ),
            (
                host.transfer(7, 1, 1),
                TransferError::MapNotFound { map_id: 7 },
            ),
        ];
        for (result, expected) in errors {
            assert_eq!(result, Err(expected));
        }
        assert_eq!((host.player.tile_x, host.player.tile_y), (3, 4));
        assert_eq!(
            synthetic_host().transfer(0, 1, 1),
            Err(TransferError::NoDataDirectory)
        );
    }

    #[test]
    fn touch_transfer_events_move_the_player() {
        let mut host = fixture_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        add_script(&mut host, px, py - 1, 3, vec![transfer_command(0, 2, 3)]);
        walk(&mut host, Direction::Up, DEFAULT_WALK_TICKS + 1);
        assert_eq!((host.player.tile_x, host.player.tile_y), (2, 3));
        assert!(!host.player.is_moving);
        // The reloaded map has no events; the transfer event then completes.
        assert!(host.map.events.is_empty());
        host.step();
        assert!(!host.events.is_busy());
        // Transfers to missing maps are skipped; the event still finishes.
        add_script(&mut host, 2, 2, 3, vec![transfer_command(9, 1, 1)]);
        walk(&mut host, Direction::Up, DEFAULT_WALK_TICKS + 1);
        host.step();
        assert_eq!((host.player.tile_x, host.player.tile_y), (2, 2));
        assert!(!host.events.is_busy());
    }

    /// Walks the Sample Game's town exit to `SampleMapB` and back
    /// (`.targets/wolf_game`, not checked in). Skipped when absent.
    #[test]
    fn sample_game_exits_connect_the_maps() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return;
        }
        let mut host = EngineHost::new(AssetLoader::load_from(Some(&dir)));
        assert_eq!(host.map.events.len(), 24, "starts on SampleMapA");
        // CE 48 sets the hero's move speed by a move route (line 163, tick
        // 3), which holds the hero until it ends.
        for _ in 0..4 {
            host.step();
        }
        // "[Transfer to B]" at (15, 0), touch, 4 wide: [-1, 12, 24, 2, 16].
        host.player.warp(15, 1);
        walk(&mut host, Direction::Up, DEFAULT_WALK_TICKS + 1);
        assert_eq!((host.map.width, host.map.height), (30, 30));
        assert_eq!((host.player.tile_x, host.player.tile_y), (12, 24));
        assert_eq!(host.map.events.len(), 6);
        assert!(
            host.event_textures
                .contains_key("CharaChip/Animal_Dog1_pochi.png")
        );
        // "Transfer to A" at (11, 26) covers x 9..=13 of row 26.
        walk(&mut host, Direction::Down, 2 * DEFAULT_WALK_TICKS + 2);
        assert_eq!(
            (host.map.width, host.map.height, host.map.events.len()),
            (40, 30, 24)
        );
    }

    /// The Sample Game (`.targets/wolf_game`, not checked in), or `None`.
    fn sample_host() -> Option<EngineHost> {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../.targets/wolf_game/Data");
        if !dir.is_dir() {
            eprintln!("skipped: {} not found", dir.display());
            return None;
        }
        Some(EngineHost::new(AssetLoader::load_from(Some(&dir))))
    }

    /// Faces `facing` at `(x, y)`, presses confirm, then keeps pressing it
    /// (picking the first choice) until the event ends. Returns the
    /// messages and choice prompts shown, in order.
    fn interact(host: &mut EngineHost, x: i32, y: i32, facing: Direction) -> Vec<String> {
        host.player.warp(x, y);
        host.player.facing = facing;
        let mut transcript = Vec::new();
        for _ in 0..200 {
            press_action(host);
            if let Some(prompt) = host.events.interpreter.choices() {
                transcript.push(format!("[{}]", prompt.options.join(" | ")));
            } else if let Some(text) = host.events.message() {
                transcript.push(text.to_owned());
            }
            if !host.events.is_busy() {
                return transcript;
            }
        }
        panic!("event did not finish: {transcript:?}");
    }

    fn scope(map_id: u32, event_id: u32) -> wolf_core::EventScope {
        wolf_core::EventScope { map_id, event_id }
    }

    #[test]
    fn choice_windows_render_over_the_message() {
        let mut host = synthetic_host();
        let (px, py) = (host.player.tile_x, host.player.tile_y);
        let mut prompt = EventCommand {
            str_args: vec![WolfString::new("Yes"), WolfString::new("No")],
            ..message_command("")
        };
        prompt.command_type = 102;
        prompt.int_args = vec![0x32];
        add_script(
            &mut host,
            px,
            py + 1,
            0,
            vec![message_command("Well?"), prompt],
        );
        host.map.events.last_mut().unwrap().pages[0].graphic_tile_id = 0;
        press_action(&mut host);
        press_action(&mut host);
        assert_eq!(host.events.message(), Some("Well?"));
        assert!(host.events.interpreter.choices().is_some());
        host.render();
        // Message window at y 194; the 2-row choice window ends 2 px above.
        let border = wolf_render::dialog::DIALOG_BORDER;
        assert_eq!(host.framebuffer.get_pixel(4, 194), Some(border));
        assert_eq!(host.framebuffer.get_pixel(315, 191), Some(border));
        assert_eq!(host.framebuffer.get_pixel(315, 160), Some(border));
    }

    /// Runs `commands` as a map event until it ends, confirming every
    /// message; returns the messages shown.
    fn run_script(host: &mut EngineHost, commands: &[EventCommand]) -> Vec<String> {
        let scope = wolf_core::EventScope {
            map_id: host.events.map_id,
            event_id: 999,
        };
        host.events.interpreter.start(scope, commands);
        let mut shown = Vec::new();
        for _ in 0..2_000 {
            if !host.events.is_busy() {
                return shown;
            }
            if let Some(text) = host.events.message()
                && shown.last().map(String::as_str) != Some(text)
            {
                shown.push(text.to_owned());
            }
            // Confirm only what waits for it: a press on a tick the script
            // ends reaches the hero's action key.
            let interpreter = &host.events.interpreter;
            if interpreter.has_prompt() || interpreter.is_waiting_for_key() {
                press_action(host);
            } else {
                host.step();
            }
        }
        panic!("script did not finish: {shown:?}");
    }

    /// Command 210 calling Sample Game common event `id` with `args`.
    fn call(id: i32, header: i32, args: &[i32]) -> EventCommand {
        EventCommand {
            command_type: 210,
            int_args: [&[500_000 + id, header][..], args].concat(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    /// Quantity of item `item` via the Sample Game's own CE 17 into V10.
    fn owned(host: &mut EngineHost, item: i32) -> i32 {
        run_script(host, &[call(17, 0x0100_0001, &[item, 2_000_010])]);
        host.events
            .world
            .variables
            .get_int(scope(1, 999), 2_000_010)
    }

    /// Party member `slot` (1-based) from the variable database "Party".
    fn party_member(host: &EngineHost, slot: i32) -> Option<wolf_core::DbCell> {
        let address = wolf_core::database::DbAddress {
            type_name: Some("Party"),
            type_index: 0,
            data_name: None,
            data_index: 0,
            field_name: None,
            field_index: slot,
        };
        host.events
            .world
            .databases
            .get(wolf_core::DbKind::Variable, &address)
    }

    /// Variable database "Base System Variables" row `n`, field 0.
    fn base_system_variable(host: &EngineHost, n: i32) -> Option<wolf_core::DbCell> {
        let address = wolf_core::database::DbAddress {
            type_name: Some("Base System Variables"),
            type_index: 0,
            data_name: None,
            data_index: n,
            field_name: None,
            field_index: 0,
        };
        host.events
            .world
            .databases
            .get(wolf_core::DbKind::Variable, &address)
    }

    #[test]
    fn sample_game_inn_windows_are_solid_wall() {
        let Some(host) = sample_host() else {
            return;
        };
        // The inn's south wall face (y = 22): windows on layer 2 "match the
        // layer below", the wall on layer 1. From the street, every cell of
        // it is solid, windows included.
        let world = MapCollision::new(&host.map, &host.tileset);
        for x in 29..=37 {
            assert!(!world.is_passable(x, 23, Direction::Up), "({x}, 22)");
        }
    }

    #[test]
    fn sample_game_npcs_are_solid_and_exits_are_not() {
        let Some(host) = sample_host() else {
            return;
        };
        // SampleMapA: every event with a graphic blocks (none is
        // pass-through); invisible ones (exits, the door, the bed) do not.
        let solid = host.events.solid_event_tiles(&host.map.events);
        for (x, y) in [
            (9, 15),
            (30, 17),
            (4, 6),
            (20, 18),
            (7, 15),
            (35, 12),
            (31, 17),
        ] {
            assert!(solid.contains(&(x, y)), "({x}, {y}) is solid");
        }
        for (x, y) in [(15, 0), (15, 29), (34, 11), (37, 18), (31, 24)] {
            assert!(!solid.contains(&(x, y)), "({x}, {y}) is walkable");
        }
    }

    /// Index of the loaded map's event with ID `id`.
    fn event_index(host: &EngineHost, id: u32) -> usize {
        host.map.events.iter().position(|e| e.id == id).unwrap()
    }

    #[test]
    fn sample_game_npcs_face_the_player_by_route() {
        let Some(mut host) = sample_host() else {
            return;
        };
        // Menu Man (event 11, (20, 18)) and Taiga (19, (11, 20)) repeat
        // "Face Toward Leader"; the Inn Cat (18) has the same route but
        // "Don't Move", so it keeps its page's direction (7, up-left). The
        // route turns every second frame (its end takes a frame), so each position gets two.
        let (menu_man, taiga, cat) = (
            event_index(&host, 11),
            event_index(&host, 19),
            event_index(&host, 18),
        );
        for ((x, y), facing) in [((24, 18), Direction::Right), ((20, 23), Direction::Down)] {
            host.player.warp(x, y);
            host.step();
            host.step();
            assert_eq!(
                host.events.actors[menu_man].body.facing, facing,
                "at ({x}, {y})"
            );
        }
        host.player.warp(11, 16);
        host.step();
        host.step();
        assert_eq!(host.events.actors[taiga].body.facing, Direction::Up);
        assert_eq!(host.events.actors[cat].body.facing, Direction::UpLeft);
        let at = |host: &EngineHost, i: usize| {
            let body = &host.events.actors[i].body;
            (body.tile_x, body.tile_y)
        };
        assert_eq!(
            (at(&host, menu_man), at(&host, taiga)),
            ((20, 18), (11, 20))
        );
    }

    #[test]
    fn sample_game_goblin_patrols_its_route() {
        let Some(mut host) = sample_host() else {
            return;
        };
        // The Auto-Move Goblin (event 21) at (32, 17): face left, wait 30,
        // auto-move to (30, 24), wait 30, auto-move back, repeating.
        let goblin = event_index(&host, 21);
        let at = |host: &EngineHost| {
            let body = &host.events.actors[goblin].body;
            (body.tile_x, body.tile_y)
        };
        assert_eq!(at(&host), (32, 17));
        let mut visited = vec![at(&host)];
        for _ in 0..3_000 {
            host.step();
            if visited.last() != Some(&at(&host)) {
                visited.push(at(&host));
            }
        }
        let down = visited.iter().position(|&p| p == (30, 24));
        let back = down.and_then(|i| visited[i..].iter().position(|&p| p == (32, 17)));
        assert!(down.is_some() && back.is_some(), "path: {visited:?}");
        // One tile per step, never through a wall or another solid event.
        let world = MapCollision::new(&host.map, &host.tileset);
        for pair in visited.windows(2) {
            let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
            let direction = Direction::from_delta(dx, dy).expect("adjacent tiles");
            assert!(
                world.is_passable(pair[0].0, pair[0].1, direction),
                "{pair:?}"
            );
        }
    }

    #[test]
    fn sample_game_common_events_change_and_count_items() {
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(owned(&mut host, 17), 0, "no Tasty Bread yet");
        // CE 0 "Change Items": item 17, +2, message type 1 (counted item).
        let shown = run_script(&mut host, &[call(0, 3, &[17, 2, 1])]);
        assert_eq!(shown, ["Obtained Tasty Bread」 x2."]);
        assert_eq!(owned(&mut host, 17), 2);
        // Removing more than owned stops at 0 ("at least 0").
        run_script(&mut host, &[call(0, 3, &[17, -5, 0])]);
        assert_eq!(owned(&mut host, 17), 0);
        // "An abnormal Item ID": the worker aborts (172) and CE 17 returns
        // its untouched quantity, 0.
        let quantity = scope(1, 999);
        let vars = &mut host.events.world.variables;
        vars.set_int(quantity, 2_000_010, 77);
        run_script(&mut host, &[call(17, 0x0100_0001, &[-1, 2_000_010])]);
        let vars = &host.events.world.variables;
        assert_eq!(vars.get_int(quantity, 2_000_010), 0);
    }

    #[test]
    fn sample_game_chest_key_opens_the_dungeon_door() {
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(host.events.map_id, 1, "SampleMapA is map 1");
        // Without the key: locked.
        let locked = interact(&mut host, 34, 12, Direction::Up);
        assert_eq!(
            locked,
            ["It appears to be locked...\nYou must find a key somewhere."]
        );
        // Town chest (event 12) at (7, 15): gives item 19 and opens (871).
        let chest = |host: &EngineHost| {
            let event = host.map.events.iter().find(|e| e.id == 12).unwrap();
            host.events.active_page(event).map(|p| p.graphic_tile_id)
        };
        assert_eq!(chest(&host), Some(863));
        let audio = wolf_core::RecordingAudio::new();
        host.set_audio(Box::new(audio.clone()));
        let opened = interact(&mut host, 7, 16, Direction::Up);
        assert_eq!(opened, ["The chest contained the Dungeon Key!"]);
        assert_eq!(chest(&host), Some(871));
        assert_eq!(owned(&mut host, 19), 1);
        let played: Vec<String> = audio.log().sounds.into_iter().map(|s| s.file).collect();
        assert_eq!(played, ["SE/System_Get2_wolf.ogg"]);
        // With it, the door transfers to the Dungeon entrance.
        interact(&mut host, 34, 12, Direction::Up);
        assert_eq!(host.events.map_id, 3);
        assert_eq!((host.player.tile_x, host.player.tile_y), (7, 27));
        // Map BGM: SampleMapA's on install, then the Dungeon's at 80 %.
        let tracks: Vec<(String, f32)> = audio
            .log()
            .bgm_history
            .into_iter()
            .map(|t| (t.file, t.volume))
            .collect();
        assert_eq!(
            tracks,
            [
                ("BGM/Town05_Kagamiyomi.mid".to_owned(), 1.0),
                ("BGM/Dungeon02_Koya.mid".to_owned(), 0.8),
            ]
        );
    }

    #[test]
    fn sample_game_yuichi_takes_the_bread_and_joins() {
        let Some(mut host) = sample_host() else {
            return;
        };
        // Without bread he only talks.
        assert_eq!(interact(&mut host, 9, 16, Direction::Up).len(), 2);
        assert_eq!(party_member(&host, 2), Some(wolf_core::DbCell::Int(-1)));
        run_script(&mut host, &[call(0, 3, &[17, 1, 0])]);
        let transcript = interact(&mut host, 9, 16, Direction::Up);
        let lines: Vec<&str> = transcript
            .iter()
            .map(|l| l.lines().next().unwrap_or(""))
            .collect();
        assert_eq!(
            lines,
            [
                "Yuichi",
                "Yuichi",
                "[Give Tasty Bread | Some other time]",
                "Yuichi",
                // CE 0 is called with its message on.
                "Lost Tasty Bread x1.",
                "Yuichi the chicken has joined the party!",
                "Yuichi",
                "Wolfarl",
            ]
        );
        // CE 0 took the bread; CE 5 put Yuichi (ally 14) in slot 2.
        assert_eq!(owned(&mut host, 17), 0);
        assert_eq!(party_member(&host, 1), Some(wolf_core::DbCell::Int(12)));
        assert_eq!(party_member(&host, 2), Some(wolf_core::DbCell::Int(14)));
        assert!(
            host.events.active_page(&host.map.events[0]).is_none(),
            "gone"
        );
    }

    /// Each frame of the running event, outermost first: the common event's
    /// name (or "map event") and the opcode it stopped at.
    fn call_stack(host: &EngineHost) -> Vec<String> {
        host.events
            .interpreter
            .call_stack()
            .iter()
            .map(|&(ce, pc)| match ce {
                Some(id) => {
                    let event = host.events.world.common_events.get(id);
                    let name = event.map_or("?", |e| e.name.as_str());
                    let opcode = event
                        .and_then(|e| e.commands.get(pc.saturating_sub(1)))
                        .map_or(0, |c| c.command_type);
                    format!("CE {id} {name:?} line {} (command {opcode})", pc - 1)
                }
                None => format!("map event line {}", pc.saturating_sub(1)),
            })
            .collect()
    }

    fn in_common_event(host: &EngineHost, name: &str) -> bool {
        host.events.interpreter.call_stack().iter().any(|(ce, _)| {
            let event = ce.and_then(|id| host.events.world.common_events.get(id));
            event.is_some_and(|c| c.name == name)
        })
    }

    /// Writes the current frame to `target/headless/<name>.png` for review.
    fn save_frame(host: &EngineHost, name: &str) -> std::path::PathBuf {
        let dir =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/headless");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.png"));
        let fb = &host.framebuffer;
        image::save_buffer(
            &path,
            &fb.to_rgba_bytes(),
            fb.width,
            fb.height,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        path
    }

    /// What a headless run of an event saw.
    #[derive(Debug)]
    struct HeadlessRun {
        completed: bool,
        ticks: u32,
        messages: Vec<String>,
        /// The menu frame saved, if one was shown.
        menu_frame: Option<std::path::PathBuf>,
    }

    /// Drives the running event for up to `budget` ticks, pressing confirm
    /// every other tick (picking the first option of every menu).
    fn drive(host: &mut EngineHost, budget: u32) -> HeadlessRun {
        let confirm = InputSnapshot {
            action: true,
            ..InputSnapshot::default()
        };
        let mut run = HeadlessRun {
            completed: false,
            ticks: 0,
            messages: Vec::new(),
            menu_frame: None,
        };
        for tick in 0..budget {
            host.input = if tick % 2 == 0 {
                confirm
            } else {
                InputSnapshot::default()
            };
            host.step();
            run.ticks = tick + 1;
            if let Some(text) = host.events.message()
                && run.messages.last().map(String::as_str) != Some(text)
            {
                run.messages.push(text.to_owned());
            }
            if run.menu_frame.is_none()
                && host.events.interpreter.is_waiting_for_key()
                && in_common_event(host, "X◆Battle Process")
                && host.events.world.pictures.len() > 4
            {
                host.render();
                run.menu_frame = Some(save_frame(host, "dungeon_battle_menu"));
            }
            if !host.events.is_busy() {
                run.completed = true;
                break;
            }
        }
        run
    }

    #[test]
    fn sample_game_base_system_initializes_itself() {
        let Some(mut host) = sample_host() else {
            return;
        };
        let system = |host: &EngineHost, n: i32| {
            host.events
                .world
                .variables
                .get_int(scope(1, 0), 9_000_000 + n)
        };
        assert_eq!(system(&host, 9), 0);
        host.step();
        // CE 48 "Base System Auto-Init" reads the last-used save slot first:
        // its 221 (line 19) ends the first tick.
        assert_eq!(system(&host, 9), 0);
        host.step();
        // The second tick runs "Other Basic Game Settings" (system variables
        // 9 and 37), then its "finish flag" C[99].
        assert_eq!((system(&host, 9), system(&host, 37)), (500, 2));
        assert_eq!(host.events.world.common_selves.int(48, 99), 1);
        // The read-only system variables from Game.exe and Game.dat.
        let read_only: Vec<i32> = (111..=119).map(|n| system(&host, n)).collect();
        assert_eq!(read_only, [1, 0, 0, 10_000, 369, 320, 240, 16, 1]);
        // Lines 40-47: Game.exe 3.69 >= 2.20, so the coordinate scale is
        // sys 116 / 32 and sys 117 / 24 (x10): 10 for 320 x 240.
        assert_eq!(
            [97, 98].map(|n| base_system_variable(&host, n)),
            [
                Some(wolf_core::DbCell::Int(10)),
                Some(wolf_core::DbCell::Int(10))
            ]
        );
        for _ in 0..120 {
            host.step();
        }
        // Parked in its long wait; the other parallel events loop on.
        assert!(host.events.parallel.is_running(48));
        assert!(host.events.parallel.is_running(63));
        assert!(!host.events.parallel.is_running(39), "C[99] is 0: off");
        assert!(!host.events.is_busy(), "nothing holds the player");
    }

    #[test]
    fn sample_game_title_event_waits_for_the_hero_spin() {
        // TitleMap event 0 "Title Event" is autorun (trigger 1): it starts
        // by itself on the first tick. "Start" (line 54) moves to
        // SampleMapA; line 60 zooms the map to 200 % around (160, 120) over
        // 10 frames (290 target 2); line 62 spins the hero with eight right
        // turns two frames apart, then jumps in place; line 63 (202) waits
        // for the route, line 64 waits 7 frames, line 66 talks; line 70
        // zooms back to 100 %.
        let Some(mut host) = sample_host() else {
            return;
        };
        host.transfer(0, 10, 7).unwrap();
        assert!(!host.events.is_busy(), "nothing runs before the first tick");
        let mut route_ticks = Vec::new();
        let mut turned_at = 0;
        let mut first_message = None;
        let mut zoomed_at = None;
        let mut facing = host.player.facing;
        let mut completed = false;
        for tick in 0..2_000 {
            // Confirm every other tick picks "Start" on the title menu and
            // dismisses the messages.
            host.input = InputSnapshot {
                action: tick % 2 == 0,
                ..InputSnapshot::default()
            };
            host.step();
            if tick == 0 {
                assert!(host.events.is_busy(), "the autorun event started");
                assert_eq!(host.events.interpreter.event_id(), Some(0));
            }
            if !host.events.world.routes_running.is_empty() {
                route_ticks.push(tick);
            }
            if host.player.facing != facing {
                facing = host.player.facing;
                turned_at = tick;
            }
            if first_message.is_none() && host.events.message().is_some() {
                first_message = Some(tick);
                assert_eq!(host.events.world.map_zoom.percent(), 200);
            }
            if zoomed_at.is_none() && host.events.world.map_zoom.percent() == 200 {
                zoomed_at = Some(tick);
            }
            if !host.events.is_busy() {
                completed = true;
                break;
            }
        }
        assert!(completed, "the title event ends");
        assert_eq!(host.events.map_id, 1, "Start moved to SampleMapA");
        let route_end = *route_ticks.last().expect("the hero's route ran") + 1;
        // The jump at speed 3 keeps the route going 12 frames after the
        // last turn (and its 2-frame wait), and so the event waiting.
        assert!(
            route_end >= turned_at + 12,
            "route ended on tick {route_end}, last turn on tick {turned_at}"
        );
        assert_eq!(facing, Direction::Down, "eight right turns");
        let first_message = first_message.expect("the event talks");
        assert!(
            first_message >= route_end + 7,
            "message on tick {first_message}, route ended on tick {route_end}"
        );
        // The zoom took its 10 frames, and was undone at the end.
        let zoomed_at = zoomed_at.expect("the map zoomed in");
        assert!(zoomed_at < route_end, "zoomed on tick {zoomed_at}");
        assert_eq!(host.events.world.map_zoom.percent(), 100);
        assert!(
            host.skipped.is_empty(),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn sample_game_transitions_wipe_through_the_rule_image() {
        // SysDataBase type 11 "Transition Types" row 0 "Horizontal Fade". A 160 of kind 0 then 161 / 162 wipes through it.
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(
            host.events.world.transition_image_file(0).as_deref(),
            Some("SystemFile/Transition_Fade.png")
        );
        assert_eq!(host.events.world.transition_image_file(99), None);
        host.events.world.transition.set(0, 20, false);
        host.render();
        assert!(host.events.world.screen_transition.prepare());
        host.step();
        let frozen = host.framebuffer.clone();
        let settings = host.events.world.transition;
        assert!(host.events.world.screen_transition.execute(&settings));
        // Turn the scene white so the wipe shows where it reached.
        host.map.layer_count = 0;
        host.clear_color = Color::rgb(255, 255, 255);
        let mut drawn = Vec::new();
        while host.events.world.screen_transition.is_running() {
            host.step();
            host.render();
            let row = host.framebuffer.width as usize * (host.framebuffer.height as usize / 2);
            let line = &host.framebuffer.pixels[row..row + host.framebuffer.width as usize];
            let frozen_line = &frozen.pixels[row..row + frozen.width as usize];
            drawn.push(line.iter().zip(frozen_line).filter(|(a, b)| a == b).count());
        }
        // A horizontal wipe, not a crossfade: part of the line still shows
        // the frozen frame unchanged midway, and less of it as it goes on.
        let width = host.framebuffer.width as usize;
        assert!(drawn.len() >= 10, "drawn: {drawn:?}");
        let middle = drawn[drawn.len() / 2];
        assert!(middle > 0 && middle < width, "drawn: {drawn:?}");
        assert!(drawn.windows(2).all(|w| w[1] <= w[0]), "drawn: {drawn:?}");
    }

    #[test]
    fn sample_game_recoverer_flashes_the_screen() {
        // Dungeon event 1 "Recoverer" line 4: `151 [0x0196C896, 20]`, the
        // flash (bit 24) of 150 %, 200 %, 150 % over 20 frames: white,
        // fading over 21 frames, the first drawn at 20 / 21; then the
        // event calls common event 4 (`500004`) and plays its sound.
        let Some(mut host) = sample_host() else {
            return;
        };
        host.transfer(3, 7, 6).unwrap();
        let (x, y) = host
            .map
            .events
            .iter()
            .find(|e| e.name.as_str() == "Recoverer")
            .map(|e| (e.x, e.y))
            .expect("the Dungeon has a Recoverer");
        host.player.warp(x, y + 1);
        host.player.facing = Direction::Up;
        let mut alphas = Vec::new();
        let mut completed = false;
        for tick in 0..600 {
            // Confirm the question, "Full recovery" and its reply; then let
            // go, so the event does not start again.
            host.input = InputSnapshot {
                action: tick % 2 == 0 && alphas.is_empty(),
                ..InputSnapshot::default()
            };
            host.step();
            if let Some((color, alpha)) = host.events.world.screen_tone.flash_overlay() {
                assert_eq!(color, [255; 3]);
                if alphas.is_empty() {
                    host.render();
                    let pixel = host.framebuffer.get_pixel(0, 0).unwrap();
                    assert!(pixel.r >= 242 && pixel.g >= 242 && pixel.b >= 242);
                }
                alphas.push(alpha);
            }
            let flashing = host.events.world.screen_tone.flash_overlay().is_some();
            if tick > 0 && !host.events.is_busy() && !alphas.is_empty() && !flashing {
                completed = true;
                break;
            }
        }
        assert!(completed, "the Recoverer's event and flash end");
        assert_eq!(alphas.len(), 20, "flash alphas: {alphas:?}");
        assert_eq!((alphas[0], alphas[19]), (242, 12));
        assert!(host.events.world.screen_tone.is_neutral());
        assert!(
            host.skipped.is_empty(),
            "skipped: {:?}",
            host.skipped
                .iter()
                .map(|c| host.describe(c))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn sample_game_dungeon_chest_battle_runs_headlessly() {
        let Some(mut host) = sample_host() else {
            return;
        };
        host.transfer(3, 7, 6).unwrap();
        host.player.facing = Direction::Up;
        press_action(&mut host);
        assert!(host.events.is_busy(), "the chest's event starts");
        let run = drive(&mut host, 40_000);
        let entered = host.skipped.iter().any(|c| {
            c.common_event
                .and_then(|id| host.events.world.common_events.get(id))
                .is_some_and(|e| e.name.starts_with('X'))
        }) || run.menu_frame.is_some();
        eprintln!(
            "headless Dungeon chest run: {} after {} ticks",
            if run.completed {
                "ended"
            } else {
                "still running"
            },
            run.ticks
        );
        eprintln!("  messages: {:?}", run.messages);
        eprintln!("  menu frame: {:?}", run.menu_frame);
        match host.skipped.first() {
            Some(first) => eprintln!("  first skipped: {}", host.describe(first)),
            None => eprintln!("  nothing skipped"),
        }
        let mut by_opcode = std::collections::BTreeMap::new();
        for command in &host.skipped {
            *by_opcode.entry(command.opcode).or_insert(0) += 1;
        }
        eprintln!("  places skipped, by opcode: {by_opcode:?}");
        if !run.completed {
            eprintln!("  stopped in: {:?}", call_stack(&host));
        }
        assert!(entered, "the challenge reaches the Base System's battle");
        // It must not hang silently: it ends, or names what it skipped.
        assert!(
            run.completed || !host.skipped.is_empty(),
            "still running with nothing reported: {:?}",
            call_stack(&host)
        );
    }

    #[test]
    fn sample_game_half_tile_movement_is_opt_in() {
        // the Sample Game's Game.dat settings byte 8 is 0, "0.5
        // Tile". The host moves whole tiles until it opts in.
        let Some(mut host) = sample_host() else {
            return;
        };
        assert_eq!(host.events.step_unit, StepUnit::Whole);
        host.use_game_step_unit();
        assert_eq!(host.events.step_unit, StepUnit::Half);
        host.transfer(1, 15, 21).unwrap();
        walk(&mut host, Direction::Left, DEFAULT_WALK_TICKS / 2 + 1);
        assert_eq!(
            host.player.position(),
            wolf_core::HalfPoint { x: 29, y: 42 },
            "half a tile left"
        );
        // The Innkeeper (30, 17) behind the counter (29..=31, 18), from
        // (30, 19) facing up.
        host.transfer(1, 30, 19).unwrap();
        host.player.facing = Direction::Up;
        press_action(&mut host);
        assert!(host.events.is_busy(), "the Innkeeper's event starts");
    }

    #[test]
    fn sample_game_dungeon_chest_battle_runs_with_half_tiles() {
        let Some(mut host) = sample_host() else {
            return;
        };
        host.use_game_step_unit();
        host.transfer(3, 7, 6).unwrap();
        host.player.facing = Direction::Up;
        press_action(&mut host);
        assert!(host.events.is_busy(), "the chest's event starts");
        let run = drive(&mut host, 40_000);
        eprintln!(
            "half-tile Dungeon chest run: completed {} after {} ticks, skipped {}",
            run.completed,
            run.ticks,
            host.skipped.len()
        );
        assert!(run.completed, "the battle ends");
        assert!(host.skipped.is_empty());
    }

    /// Steps walked back and forth on `SampleMapB`'s encounter zone, with
    /// the random numbers seeded with `seed`, before a battle starts.
    fn steps_to_encounter(seed: u64) -> Option<u32> {
        let mut host = sample_host()?;
        host.events.world.random = wolf_core::SeededRandom::new(seed);
        // "Enemy Encounter" at (7, 11): player touch over x 3..=11, y 8..=14,
        // calling CE 37 "Random Encounter" with 20 steps. Each step adds
        // 100000 / 20 to Base System variable 65; at 100000 a battle starts
        // with a randomly picked enemy group, and the next count starts
        // within ±20,000 (both rolled with the seed).
        host.transfer(2, 6, 11).unwrap();
        for step in 1..=60 {
            let direction = if step % 2 == 0 {
                Direction::Left
            } else {
                Direction::Right
            };
            walk(&mut host, direction, DEFAULT_WALK_TICKS + 1);
            for _ in 0..4 {
                host.step();
                if in_common_event(&host, "X◆Battle Process") {
                    return Some(step);
                }
            }
        }
        panic!("no battle after 60 steps (seed {seed})");
    }

    #[test]
    fn sample_game_encounter_zone_rolls_a_battle() {
        let Some(steps) = steps_to_encounter(2024) else {
            return;
        };
        assert!((1..=30).contains(&steps), "battle after {steps} steps");
        assert_eq!(
            steps_to_encounter(2024),
            Some(steps),
            "same seed, same roll"
        );
    }

    #[test]
    fn synthetic_games_are_silent() {
        let mut host = synthetic_host();
        assert_eq!(host.mixer.bgm(), None);
        let audio = wolf_core::RecordingAudio::new();
        host.set_audio(Box::new(audio.clone()));
        host.step();
        assert_eq!(audio.log(), wolf_core::audio::AudioLog::default());
    }

    #[test]
    fn transfers_keep_music_shared_between_maps() {
        let Some(mut host) = sample_host() else {
            return;
        };
        let audio = wolf_core::RecordingAudio::new();
        host.set_audio(Box::new(audio.clone()));
        // SampleMapA and SampleMapB share "Town05": no restart.
        host.transfer(2, 12, 24).unwrap();
        host.transfer(1, 15, 1).unwrap();
        assert_eq!(audio.log().bgm_history.len(), 1);
        host.transfer(3, 7, 27).unwrap();
        assert_eq!(audio.log().bgm_history.len(), 2);
    }

    #[test]
    fn save_files_stay_in_the_game_folder() {
        let dir = std::env::temp_dir().join(format!("easywolf-saves-{}", std::process::id()));
        let files = DesktopFiles {
            game_dir: dir.clone(),
        };
        assert!(SaveFiles::write(&files, "Save\\SaveData01.sav", b"bytes"));
        assert_eq!(
            SaveFiles::read(&files, "Save/SaveData01.sav").as_deref(),
            Some(&b"bytes"[..])
        );
        assert!(dir.join("Save/SaveData01.sav").is_file(), "folder created");
        for outside in ["../x.sav", "Save/../../x.sav", "/tmp/x.sav", "C:/x.sav"] {
            assert!(!SaveFiles::write(&files, outside, b"x"), "{outside}");
            assert_eq!(SaveFiles::read(&files, outside), None, "{outside}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
