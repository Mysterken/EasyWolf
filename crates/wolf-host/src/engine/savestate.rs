//! Savestates of a running game (`.ewstate`): [`EngineHost::capture_state_bytes`] and
//! [`EngineHost::restore_state_bytes`].
//!
//! The core's state ([`wolf_core::savestate`]) is wrapped with the host's own: the clocks, the
//! camera, the panorama and fog scroll, the window animations, the map's tiles as the events
//! left them, the boot veil and the audio mixer. The whole is deflated behind
//! [`COMPRESSED_STATE_MAGIC`]; a restore also takes an uncompressed `EWSTATE` state.

use std::borrow::Cow;

use wolf_core::command_list::CommandList;
use wolf_core::savestate::{
    FrameSource, Persist, PersistInPlace, Reader, StateBuilder, StateError, StateFile, StateMeta,
    Writer, tags,
};
use wolf_parsers::map::WolfMapEvent;

use super::*;

/// The first bytes of a deflated savestate: the magic and its version, then the length of the
/// state inflated (`u64`, little-endian) and the zlib stream.
pub const COMPRESSED_STATE_MAGIC: &[u8; 8] = b"EWSTZ\0\x01\0";

/// The largest state a restore inflates, far beyond any game's (a guard against a corrupt
/// length).
const MAX_STATE_BYTES: usize = 1 << 30;

/// The host's section: clocks, camera, scrolls, window animations, the map's tiles, the veil.
const TAG_HOST: u16 = tags::HOST_FIRST;
/// The audio mixer's section: what plays, its fades and the sounds waiting for their delay.
const TAG_MIXER: u16 = 0x101;
/// Where each playing video is. Optional: a state without it starts its videos over.
const TAG_VIDEOS: u16 = 0x102;

/// Why a savestate was not restored. The game is left as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateRestoreError {
    /// The state does not read ([`StateError`]).
    State(StateError),
    /// A deflated state does not inflate.
    Compression,
    /// The state was taken in another game ([`EngineHost::restore_state_bytes_unchecked`]
    /// restores it anyway).
    GameMismatch {
        /// The title of the game running.
        expected: String,
        /// The title the state was taken in.
        found: String,
    },
    /// The map the state was taken on, or one a running event came from, cannot be loaded.
    MapUnavailable {
        /// The map.
        map_id: u32,
    },
}

impl fmt::Display for StateRestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::State(error) => error.fmt(f),
            Self::Compression => f.write_str("the savestate does not inflate"),
            Self::GameMismatch { expected, found } => write!(
                f,
                "the savestate was taken in {found:?}, not in {expected:?}"
            ),
            Self::MapUnavailable { map_id } => {
                write!(f, "map {map_id} of the savestate cannot be loaded")
            }
        }
    }
}

impl std::error::Error for StateRestoreError {}

impl From<StateError> for StateRestoreError {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRestoreReport {
    /// What the state says about itself.
    pub meta: StateMeta,
    /// Whether the state's map was loaded (it was not the map shown).
    pub map_reloaded: bool,
}

/// The host's part of a state, read in full before anything is changed.
struct HostState {
    tick_count: u64,
    autotile_frame: u32,
    play_time: Vec<u8>,
    camera: (f32, f32),
    panorama_spec: Option<MapPanoramaSpec>,
    panorama_accum: (f32, f32),
    fog: FogLayer,
    cursor_pulse: (u32, u32),
    choice_fade: (u8, bool, bool),
    continue_icon: u32,
    map_size: (u32, u32, u32),
    tileset_id: u32,
    tiles: Vec<u32>,
    passability: Vec<u32>,
    boot_veil: (bool, Option<usize>, bool),
}

impl HostState {
    fn read(r: &mut Reader<'_>) -> Result<Self, StateError> {
        Ok(Self {
            tick_count: r.load()?,
            autotile_frame: r.load()?,
            play_time: {
                // Checked here, so the commit cannot fail half way.
                let bytes: Vec<u8> = r.load()?;
                let mut check = Reader::new(&bytes);
                PlayTime::new().load_state(&mut check)?;
                check.finish()?;
                bytes
            },
            camera: r.load()?,
            panorama_spec: r.load()?,
            panorama_accum: r.load()?,
            fog: r.load()?,
            cursor_pulse: r.load()?,
            choice_fade: r.load()?,
            continue_icon: r.load()?,
            map_size: r.load()?,
            tileset_id: r.load()?,
            tiles: r.load()?,
            passability: r.load()?,
            boot_veil: r.load()?,
        })
    }
}

/// The state `bytes` hold, inflated when they are deflated.
fn inflate_state(bytes: &[u8]) -> Result<Cow<'_, [u8]>, StateRestoreError> {
    let Some(rest) = bytes.strip_prefix(COMPRESSED_STATE_MAGIC.as_slice()) else {
        return Ok(Cow::Borrowed(bytes));
    };
    let (len, stream) = rest.split_first_chunk::<8>().ok_or(StateError::Truncated)?;
    let len = usize::try_from(u64::from_le_bytes(*len))
        .ok()
        .filter(|&len| len <= MAX_STATE_BYTES)
        .ok_or(StateRestoreError::Compression)?;
    let inflated = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(stream, len)
        .map_err(|_| StateRestoreError::Compression)?;
    if inflated.len() != len {
        return Err(StateRestoreError::Compression);
    }
    Ok(Cow::Owned(inflated))
}

/// The uncompressed state `raw` deflated behind [`COMPRESSED_STATE_MAGIC`], as
/// [`EngineHost::capture_state_bytes`] writes it.
pub(super) fn deflate_state(raw: &[u8]) -> Vec<u8> {
    let mut out = COMPRESSED_STATE_MAGIC.to_vec();
    out.extend_from_slice(&u64::try_from(raw.len()).unwrap_or(u64::MAX).to_le_bytes());
    out.extend_from_slice(&miniz_oxide::deflate::compress_to_vec_zlib(raw, 6));
    out
}

/// The commands of the page `page_index` of event `event_id` among `events`.
fn page_commands(
    events: &[WolfMapEvent],
    event_id: u32,
    page_index: usize,
) -> Option<Arc<CommandList>> {
    let event = events.iter().find(|event| event.id == event_id)?;
    let page = event.pages.get(page_index)?;
    Some(Arc::new(CommandList::from(page.commands.as_slice())))
}

impl EngineHost {
    /// The running game as a savestate: the core's state and the host's, deflated. It is
    /// taken between two ticks, and [`Self::restore_state_bytes`] puts the game back so that
    /// the same input gives the same ticks.
    pub fn capture_state_bytes(&self) -> Vec<u8> {
        deflate_state(&self.capture_state_raw())
    }

    /// [`Self::capture_state_bytes`] before it is deflated (an `EWSTATE` state).
    pub fn capture_state_raw(&self) -> Vec<u8> {
        self.build_state().finish()
    }

    /// The sections of [`Self::capture_state_raw`], not yet put together.
    pub(super) fn build_state(&self) -> StateBuilder {
        let mut builder = StateBuilder::new(&self.state_meta());
        builder.core(&self.events, &self.player);
        builder.section(TAG_HOST, |w| self.save_host_state(w));
        builder.section(TAG_MIXER, |w| self.mixer.save(w));
        builder.section(TAG_VIDEOS, |w| self.videos.places().save(w));
        builder
    }

    /// What a state of the game as it is now says about itself.
    fn state_meta(&self) -> StateMeta {
        StateMeta {
            game_title: self.start.title.clone(),
            adjusted_version: self.start.system_info.adjusted_version,
            footer_byte: self.start.system_info.footer_byte,
            tick_count: self.tick_count,
            autotile_frame: self.autotile_frame,
            play_time_ms: self.play_time.play_ms(),
            map_id: self.events.map_id,
            hero_tile: (self.player.tile_x, self.player.tile_y),
        }
    }

    fn save_host_state(&self, w: &mut Writer) {
        self.tick_count.save(w);
        self.autotile_frame.save(w);
        let mut play_time = Writer::new();
        self.play_time.save_state(&mut play_time);
        play_time.into_bytes().save(w);
        (self.camera.x, self.camera.y).save(w);
        self.panorama_spec.save(w);
        self.panorama_accum.save(w);
        self.fog.save(w);
        self.cursor_pulse.raw().save(w);
        self.choice_fade.raw().save(w);
        self.continue_icon.raw().save(w);
        (self.map.width, self.map.height, self.map.layer_count).save(w);
        self.map.tileset_id.save(w);
        self.map.tiles.save(w);
        self.tileset.passability_flags.save(w);
        (
            self.boot_veil,
            self.boot_veil_pictures,
            self.boot_veil_autorun,
        )
            .save(w);
    }

    /// What the savestate `bytes` say about themselves, without restoring them.
    ///
    /// # Errors
    ///
    /// The bytes are not a savestate this build reads.
    pub fn peek_state_meta(bytes: &[u8]) -> Result<StateMeta, StateRestoreError> {
        Ok(StateMeta::peek(&inflate_state(bytes)?)?)
    }

    /// Puts the game back as the savestate `bytes` hold it ([`Self::capture_state_bytes`]):
    /// its map (loaded when another is shown), every interpreter, character, picture and
    /// variable, the clocks and the music. Textures are loaded again and the render caches
    /// dropped. Nothing changes unless the whole state reads.
    ///
    /// # Errors
    ///
    /// The state does not read, was taken in another game (both titles known and different;
    /// see [`Self::restore_state_bytes_unchecked`]), or names a map or a running event the
    /// game's files do not have.
    pub fn restore_state_bytes(
        &mut self,
        bytes: &[u8],
    ) -> Result<StateRestoreReport, StateRestoreError> {
        self.restore_state(bytes, true)
    }

    /// [`Self::restore_state_bytes`] without the check that the state was taken in this game.
    ///
    /// # Errors
    ///
    /// As [`Self::restore_state_bytes`], but for the game check.
    pub fn restore_state_bytes_unchecked(
        &mut self,
        bytes: &[u8],
    ) -> Result<StateRestoreReport, StateRestoreError> {
        self.restore_state(bytes, false)
    }

    fn restore_state(
        &mut self,
        bytes: &[u8],
        check_game: bool,
    ) -> Result<StateRestoreReport, StateRestoreError> {
        let raw = inflate_state(bytes)?;
        let file = StateFile::parse(&raw)?;
        if check_game {
            self.check_state_game(&file.meta)?;
        }
        let mut host = read_host_section(&file, TAG_HOST, HostState::read)?;
        let mixer = read_host_section(&file, TAG_MIXER, AudioMixer::load)?;
        let videos = match file.section(TAG_VIDEOS) {
            Some(_) => read_host_section(&file, TAG_VIDEOS, Vec::<(String, u64)>::load)?,
            None => Vec::new(),
        };
        let map_id = file.meta.map_id;
        let map_reloaded = map_id != self.events.map_id;
        let mut map = if map_reloaded {
            self.load_state_map(map_id)?
        } else {
            self.map.clone()
        };
        self.restore_core_state(&file, &map)?;
        // Nothing fails from here on.
        (map.width, map.height, map.layer_count) = host.map_size;
        map.tileset_id = host.tileset_id;
        map.tiles = std::mem::take(&mut host.tiles);
        self.commit_state_map(map, map_reloaded, &host.passability);
        self.commit_host_state(&host, mixer);
        self.rehydrate_after_restore();
        self.restore_videos(&videos);
        // What a finger still had to do, and where things were last drawn, belong to the
        // moment left.
        self.drop_pending_input();
        self.motion.forget();
        // The recorded input and pre-states lead up to another moment of the game.
        self.reset_developer_recording();
        self.forget_recorded_starts();
        Ok(StateRestoreReport {
            meta: file.meta.clone(),
            map_reloaded,
        })
    }

    /// Refuses a state taken in another game: both titles known and different.
    fn check_state_game(&self, meta: &StateMeta) -> Result<(), StateRestoreError> {
        let expected = &self.start.title;
        let found = &meta.game_title;
        if !expected.is_empty() && !found.is_empty() && expected != found {
            return Err(StateRestoreError::GameMismatch {
                expected: expected.clone(),
                found: found.clone(),
            });
        }
        Ok(())
    }

    /// Map `map_id` as its file holds it.
    fn load_state_map(&self, map_id: u32) -> Result<WolfMap, StateRestoreError> {
        self.files
            .as_deref()
            .and_then(|files| AssetLoader::load_map_by_id(files, map_id))
            .ok_or(StateRestoreError::MapUnavailable { map_id })
    }

    /// The core's sections into the runner and the hero, the frames bound to the common
    /// events and to the pages of `map` (the state's map) or of the map files.
    fn restore_core_state(
        &mut self,
        file: &StateFile<'_>,
        map: &WolfMap,
    ) -> Result<(), StateRestoreError> {
        let common_events = self.events.world.common_events.clone();
        let files = self.files.clone();
        let state_map = file.meta.map_id;
        let mut other_maps: HashMap<u32, Option<WolfMap>> = HashMap::new();
        let mut resolve = |source: FrameSource| match source {
            FrameSource::CommonEvent(id) => common_events
                .get(id)
                .map(|event| Arc::clone(&event.commands)),
            FrameSource::MapEvent {
                map_id,
                event_id,
                page_index,
            } if map_id == state_map => page_commands(&map.events, event_id, page_index),
            FrameSource::MapEvent {
                map_id,
                event_id,
                page_index,
            } => {
                let other = other_maps.entry(map_id).or_insert_with(|| {
                    files
                        .as_deref()
                        .and_then(|files| AssetLoader::load_map_by_id(files, map_id))
                });
                page_commands(&other.as_ref()?.events, event_id, page_index)
            }
            // A list the host built itself is not in the game's data.
            FrameSource::Synthetic => None,
        };
        file.restore_core(
            &mut self.events,
            &mut self.player,
            &map.events,
            &mut resolve,
        )?;
        Ok(())
    }

    /// Shows `map` (the state's, with its saved tiles): a new map or tileset loads its images,
    /// and the passability command 240 left is put back.
    fn commit_state_map(&mut self, map: WolfMap, map_reloaded: bool, passability: &[u32]) {
        self.pending_transfer = None;
        self.pending_follow_up = None;
        self.cancel_tap_to_walk();
        self.last_tap_walk = None;
        let tileset_changed = map.tileset_id != self.map.tileset_id;
        self.map = map;
        if map_reloaded || tileset_changed {
            if let Some(files) = self.files.clone() {
                let assets = AssetLoader::load_map_assets(
                    &*files,
                    &self.map,
                    self.tile_size,
                    &mut Vec::new(),
                );
                self.tileset = assets.tileset;
                self.base_texture = assets.base_texture;
                self.autotile_textures = assets.autotile_textures;
                self.event_textures = assets.event_textures;
            }
            self.watch_event_sheets();
        }
        self.tileset.past_end_passes = self.events.compat.tiles_past_set_open;
        if passability.len() == self.tileset.passability_flags.len() {
            self.tileset.passability_flags.copy_from_slice(passability);
        }
    }

    /// The host's clocks, camera, scrolls, animations and audio, from the state.
    fn commit_host_state(&mut self, host: &HostState, mixer: AudioMixer) {
        self.tick_count = host.tick_count;
        self.autotile_frame = host.autotile_frame;
        // The play time read in full when the section was; it cannot fail here.
        let _ = self.play_time.load_state(&mut Reader::new(&host.play_time));
        (self.camera.x, self.camera.y) = host.camera;
        self.panorama_spec.clone_from(&host.panorama_spec);
        self.panorama_accum = host.panorama_accum;
        self.fog.clone_from(&host.fog);
        self.cursor_pulse = CursorPulse::from_raw(host.cursor_pulse);
        self.choice_fade = ChoiceFade::from_raw(host.choice_fade);
        self.continue_icon = ContinueIconState::from_raw(host.continue_icon);
        (
            self.boot_veil,
            self.boot_veil_pictures,
            self.boot_veil_autorun,
        ) = host.boot_veil;
        let previous = std::mem::replace(&mut self.mixer, mixer);
        self.mixer.restore_playback(self.audio.as_ref(), &previous);
    }

    /// Drops what was drawn or cached for the game before the restore and loads the textures
    /// the restored game shows.
    fn rehydrate_after_restore(&mut self) {
        *self.bilinear_cache.borrow_mut() = BilinearCache::default();
        self.filtered_pictures.clear();
        *self.text_cache.borrow_mut() = TextPictureCache::new();
        self.frozen_frame = None;
        self.tap_ring = None;
        self.text_entry = None;
        self.load_leader_sprite();
        self.load_follower_sprites();
        self.load_event_sheets();
        self.load_picture_textures();
        self.load_shown_images();
        if let Some(files) = self.files.clone() {
            self.panorama_texture = self
                .panorama_spec
                .as_ref()
                .and_then(|spec| load_picture_texture(&*files, &spec.file));
            self.fog_texture = self
                .fog
                .loaded_image(&self.events.world.databases)
                .and_then(|file| load_picture_texture(&*files, &file));
        } else if self.panorama_spec.is_none() {
            self.panorama_texture = None;
        }
        self.sync_metrics_base_font_size();
        self.sync_font_slots();
        // The restored panorama is the one variable 66 names: not a script's change to apply.
        self.panorama_number = self.system_var(SYSTEM_PANORAMA_NUMBER);
    }
}

/// Reads the host section `tag` of `file` in full with `read`.
fn read_host_section<T>(
    file: &StateFile<'_>,
    tag: u16,
    read: impl FnOnce(&mut Reader<'_>) -> Result<T, StateError>,
) -> Result<T, StateError> {
    let body = file
        .section(tag)
        .ok_or(StateError::Corrupt("a host section is missing"))?;
    let mut r = Reader::new(body);
    let value = read(&mut r)?;
    r.finish()?;
    Ok(value)
}

#[cfg(test)]
pub(super) mod tests;
