//! Writing the engine's state over a Game.exe state stream.
//!
//! [`NativeStream::patch`] starts from a base stream (the save the game was
//! loaded from, or another save of the same game) and overwrites the fields
//! the engine owns. Every other field keeps the base's bytes, so a field the
//! spec does not name is never guessed.
//!
//! The engine holds some fields in a coarser form than the stream: a facing
//! out of 1..9, a tile for a half tile, text without its codes, the seconds
//! of the play time for its frames. Where the engine's value is what a load
//! of the base gives, the base's own value stays (`keep_*` below); anything
//! else the engine changed is written. A field the engine does not restore
//! on a load (the tile changes, the music) is written as the engine has it.

use crate::actor::RouteTarget;
use crate::collision::BASE_TILE_SLOT_OFFSET;
use wolf_parsers::database::{DATABASE_STRING_INDICATOR, row_value_counts};
use wolf_parsers::text::{WolfEncoding, WolfString};
use wolf_parsers::{DbRawDataRow, DbTypeDat};

use crate::native_characters::{BuildNotes, CharacterBuild, LiveEvent};
use crate::native_picture_templates::{SAMPLE_PICTURE, V3_PICTURE, v200_picture};
use crate::native_stream::{
    BGM_LEVELS_RUN, BgsChannelState, CdbRow, CdbType, Character, EventTail, FORCED_FLAG_AT,
    MOVE_SPEED_AT, MapEvent, MapRecord, NativeStream, Picture, ROUTE_INDEX_AT, Raw, RawText,
    SystemField, SystemPart, V200_FOG_AT, V200_FOG_VARIABLES, V200_HERO_SHADOW_AT,
    V200_MASTER_VOLUME_VARIABLES, V200_MESSAGE_FIELDS, V200_PLAY_SECONDS_AT, V200_SYSTEM_RUN,
    V200_WINDOW_AT, V200_WINDOW_VARIABLES, v200_follower_spacing_at, v200_master_volumes_at,
    word_run_mut, write_system_fields,
};
use crate::picture::{Anchor, BlendMode, PictureSource, RestoredPicture};
use crate::save::{
    MapTiles, PLAY_FRAMES_PER_SECOND, SYSTEM_PLAY_TIME, SaveData, SavedEvent, SavedRoute,
    StateLayout, V200_MAGIC, global_number, numpad, saved_bgs,
};
use crate::screen::ScreenTone;
use crate::system_info::{SYSTEM_FOLLOWER_SPACING, SYSTEM_HERO_SHADOW};
use crate::text_codes::{ExpandedText, expand, stored_markers};
use crate::variables::{
    COMMON_SELF_COUNT, COMMON_SELF_STRINGS, CommonSelves, SELF_VARIABLE_COUNT, SYSTEM_BGM_PITCH,
    SYSTEM_BGM_VOLUME, VariableStore,
};

/// Of a picture that is not moving.
const IDLE_FRAMES: i32 = -1;

/// System variable 114, the adjusted version (x100) of `Game.dat`.
const SYSTEM_ADJUSTED_VERSION: u32 = 114;

/// The adjusted version from which a map event's tail holds its name.
const EVENT_NAME_VERSION: i32 = 0x16c;

/// The numbers in one bank of Game.exe's variable ids.
const BANK_SIZE: u32 = 100_000;

/// Why a base stream cannot be written over with the engine's state. The
/// writer then leaves the snapshot to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchRefusal {
    /// The base is a save of another map than the game's, and the game gave
    /// no map data to build the map's characters from.
    Map {
        /// The map ID the base save holds.
        base: i32,
        /// The map ID the game is on.
        game: u32,
    },
    /// The map's events are not the base's and the game gave no pages to
    /// build them from: the characters of a save are matched to the live
    /// ones by id, in order.
    EventIds,
    /// The engine's tiles are not the size of the base's map.
    TileSize,
}

/// A global number the stream has no place for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnwrittenNumber {
    /// The number's index in the engine's table (`bank * 100000 + index`).
    pub number: u32,
    /// The length of its bank in the base, `None` when the base lacks the
    /// bank.
    pub bank_length: Option<usize>,
}

/// What the writer did beyond the plain patch, for the caller to report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatchReport {
    /// Global numbers not written: a bank's length is a constant of the game
    /// (E2c), so a number beyond it, or in a bank the base lacks, is lost in
    /// a native save.
    pub unwritten: Vec<UnwrittenNumber>,
    /// Whether the map record was rebuilt from the engine's map (tiles,
    /// tileset, event characters from the pages) and not patched.
    pub rebuilt_map: bool,
    /// What the rebuilt characters had to assume.
    pub notes: BuildNotes,
}

impl PatchReport {
    /// The losses and guesses, named like [`NativeStream::differences`]
    /// names the fields in which a written stream differs from the engine's
    /// state: never a value, never game text.
    pub fn differences(&self) -> Vec<String> {
        let mut out = Vec::new();
        for lost in &self.unwritten {
            let bank = lost.number / BANK_SIZE;
            out.push(match lost.bank_length {
                Some(len) => format!(
                    "variables: V[{}] is beyond bank {bank} ({len} entries)",
                    lost.number
                ),
                None => format!(
                    "variables: V[{}] is in bank {bank}, which the base lacks",
                    lost.number
                ),
            });
        }
        for id in &self.notes.without_page {
            out.push(format!("event {id}: no page shown"));
        }
        for id in &self.notes.guessed_a4 {
            out.push(format!("event {id}: +0xa4 guessed"));
        }
        out
    }
}

impl NativeStream {
    /// Writes the engine's state over this stream: the map id, camera, tiles
    /// and the id, position, graphic and facing of each map event, the hero
    /// and the followers, the variable block, the music and the play time,
    /// the changeable database and the pictures (E.3). On a base of another
    /// map, or with other events, the map record is rebuilt from the engine's
    /// map ([`Self::rebuild_map`]). Nothing changes when the base cannot take
    /// the state.
    pub fn patch(
        &mut self,
        data: &SaveData,
        encoding: WolfEncoding,
    ) -> Result<PatchReport, PatchRefusal> {
        let same_map = i64::from(self.map.id) == i64::from(data.map_id);
        let same_events = self.map.events.len() == data.events.len()
            && self
                .map
                .events
                .iter()
                .zip(&data.events)
                .all(|(event, saved)| event.character.id == saved.id);
        let mut report = PatchReport::default();
        let text = Text(encoding);
        if same_map && same_events {
            if let Some(tiles) = &data.tiles
                && (tiles.size != self.map.size
                    || (!tiles.ids.is_empty() && tiles.ids.len() != self.map.tiles.len()))
            {
                return Err(PatchRefusal::TileSize);
            }
            self.patch_map(data, text);
        } else {
            report.notes = self.rebuild_map(data, encoding).ok_or(if same_map {
                PatchRefusal::EventIds
            } else {
                PatchRefusal::Map {
                    base: self.map.id,
                    game: data.map_id,
                }
            })?;
            report.rebuilt_map = true;
        }
        self.patch_hero(data, text, !same_map);
        self.patch_attachments(data);
        report.unwritten = self.patch_variables(&data.variables, &data.common_selves, text);
        self.patch_system(data, text);
        self.patch_cdb(data, text);
        self.patch_pictures(data, text);
        self.patch_mask(data, text);
        Ok(report)
    }

    /// Rebuilds the map record from the engine's map (E3): the id, camera,
    /// size and tiles, the chip names and tag table of the tileset, the map
    /// zoom (the 11 words after the events), and every map event's character
    /// from its page and the engine's live values. The header maps and the
    /// system block stay the base's, and so does the trailing flag block of the characters.
    /// `None`, with the stream unchanged, when the game gave no tiles,
    /// tileset or pages for the map, or an event without a record of pages.
    pub fn rebuild_map(&mut self, data: &SaveData, encoding: WolfEncoding) -> Option<BuildNotes> {
        let tiles = data.tiles.as_ref()?;
        let tileset = data.tileset.as_ref()?;
        // The tileset names the chips the record stores: a count of another build's would leave
        // part of the record stale.
        if tileset.autotile_chips.len() != self.map.autotile_chips.len() {
            return None;
        }
        let pages = &data.event_pages;
        let same_map = i64::from(self.map.id) == i64::from(data.map_id);
        // The trailing flag block holds memory Game.exe left uninitialized
        // (text fragments in the followers'); the map events of a save share
        // one block, the hero's and followers' differ. A block of the base's
        // events stands for them, else the hero's.
        let flag_block = self
            .map
            .events
            .first()
            .map_or(&self.hero_block.hero.raw_flag_d8, |event| {
                &event.character.raw_flag_d8
            })
            .clone();
        let builder = CharacterBuild {
            layout: self.layout,
            version_magic: self.version_magic,
            encoding,
            flag_block: &flag_block,
        };
        // An event tail carries the event's name from the engine version
        // 3.64 on (system variable 114); a game the
        // engine does not know the version of follows its base.
        let named = data
            .variables
            .system
            .get(&SYSTEM_ADJUSTED_VERSION)
            .map_or_else(
                || {
                    self.map
                        .events
                        .iter()
                        .any(|event| event.tail.as_ref().is_some_and(|tail| tail.flag != 0))
                },
                |&version| version >= EVENT_NAME_VERSION,
            );
        let mut notes = BuildNotes::default();
        let mut events = Vec::with_capacity(data.events.len());
        for saved in &data.events {
            let record = pages.event(u32::try_from(saved.id).ok()?)?;
            let live = saved.live.unwrap_or_else(|| LiveEvent {
                height: saved.height,
                ..LiveEvent::of_page(record.pages.len().checked_sub(1), record.pages.last())
            });
            // The same ids on another map are other events: the base's
            // character is of use only on the same map.
            let base = same_map
                .then(|| self.map.events.iter().find(|e| e.character.id == saved.id))
                .flatten()
                .map(|event| &event.character);
            let character = builder.map_event(record, saved, &live, base, &mut notes);
            let tail = self.layout.has_extended_characters().then(|| {
                if named {
                    EventTail {
                        flag: 1,
                        name: RawText::from_text(&record.name, encoding),
                    }
                } else {
                    EventTail {
                        flag: 0,
                        name: RawText::default(),
                    }
                }
            });
            events.push(MapEvent { character, tail });
        }
        let text = Text(encoding);
        let map = &mut self.map;
        map.id = i32::try_from(data.map_id).ok()?;
        map.size = tiles.size;
        if tiles.ids.is_empty() {
            map.tiles.clear();
            map.tiles_from_map_file = true;
        } else {
            map.tiles.clone_from(&tiles.ids);
            map.tiles_from_map_file = false;
        }
        map.tileset_chip = text.kept(Some(&map.tileset_chip), &tileset.chip);
        map.autotile_chips = tileset
            .autotile_chips
            .iter()
            .zip(&map.autotile_chips)
            .map(|(name, stored)| text.kept(Some(stored), name))
            .collect();
        map.tag_table.clone_from(&tileset.passability);
        drop_padding_slots(map);
        map.events = events;
        if let Some(camera) = data.camera {
            map.camera = camera;
        }
        if let Some(zoom) = &data.map_zoom {
            map.set_map_zoom(zoom);
        }
        Some(notes)
    }

    fn patch_map(&mut self, data: &SaveData, text: Text) {
        if let Some(camera) = data.camera {
            self.map.camera = camera;
        }
        if let Some(zoom) = &data.map_zoom {
            self.map.set_map_zoom(zoom);
        }
        if let Some(MapTiles { ids, .. }) = &data.tiles {
            if ids.is_empty() {
                self.map.tiles.clear();
                self.map.tiles_from_map_file = true;
            } else {
                self.map.tiles.clone_from(ids);
                self.map.tiles_from_map_file = false;
            }
        }
        // A table still as long as the engine's holds the empty slots an older writer left in.
        if let Some(tileset) = &data.tileset
            && self.map.tag_table.len() == tileset.passability.len()
        {
            drop_padding_slots(&mut self.map);
        }
        // The `0x7D` layout's route fields are left as the base has them, and so is an event
        // saved as running, whose route a load sets up again.
        let routes = self.layout != StateLayout::Version200;
        for (event, saved) in self.map.events.iter_mut().zip(&data.events) {
            patch_event(&mut event.character, saved, text);
            if routes && event.character.kind != 1 {
                patch_route(&mut event.character, saved.forced_route.as_ref());
            }
        }
    }

    /// The pictures attached to the hero, the followers and the map events.
    fn patch_attachments(&mut self, data: &SaveData) {
        let of = |owner| data.attachments.of(owner);
        self.hero_block.hero.set_attachments(&of(RouteTarget::Hero));
        for (slot, follower) in self.hero_block.followers.iter_mut().enumerate() {
            follower.set_attachments(&of(RouteTarget::Follower(slot)));
        }
        for event in &mut self.map.events {
            if let Ok(id) = u32::try_from(event.character.id) {
                event.character.set_attachments(&of(RouteTarget::Event(id)));
            }
        }
    }

    /// The hero's tile, facing and sheet. A hero on another tile than the
    /// base's takes all five followers to its half-tile, as the transfer of
    /// `Game.exe` warps them; so does a base of another map (`elsewhere`),
    /// whose followers stand on that map's tiles. Otherwise the base's
    /// followers stand, a trail behind a hero that walked. Their graphics are
    /// the party's slots 1 to 5, as a load reads them back into the party
    /// (`NativeState` followers): a base from a game without followers holds
    /// none, and a save written over it would lose the ones on the map.
    fn patch_hero(&mut self, data: &SaveData, text: Text, elsewhere: bool) {
        // The `0x7D` layout's route fields are left as the base has them.
        let routes = self.layout != StateLayout::Version200;
        let hero = &mut self.hero_block.hero;
        let (x, y) = data.position;
        let tile = |half: i32| half.div_euclid(2);
        // The exact half tile when the data holds one on the tile it names (a tile changed on its
        // own makes the half tile stale, and the places of the followers with it), else the
        // tile's first half.
        let exact = data
            .hero_half_tile
            .filter(|at| (tile(at.x), tile(at.y)) == (x, y));
        let coherent = exact.is_some() || data.hero_half_tile.is_none();
        let wanted = exact.map_or((x.saturating_mul(2), y.saturating_mul(2)), |at| {
            (at.x, at.y)
        });
        let moved = match exact {
            Some(_) => hero.half_tile != wanted,
            None => (tile(hero.half_tile.0), tile(hero.half_tile.1)) != (x, y),
        };
        if moved {
            hero.half_tile = wanted;
        }
        hero.direction = keep_direction(data.direction, hero.direction);
        // The hero's move speed, which a route may have changed (command 29).
        if let Some(speed) = data.hero_move_speed
            && let Some(word) = hero
                .raw_counters
                .bytes
                .get_mut(MOVE_SPEED_AT..MOVE_SPEED_AT.saturating_add(2))
        {
            word.copy_from_slice(&i16::from(speed).to_le_bytes());
        }
        if let Some(height) = data.hero_height {
            patch_height(hero, height);
        }
        if routes {
            patch_route(hero, data.hero_route.as_deref());
        }
        text.keep(&mut hero.graphic, data.party.sprite(0));
        for (slot, follower) in self.hero_block.followers.iter_mut().enumerate() {
            text.keep(
                &mut follower.graphic,
                data.party.sprite(slot.saturating_add(1)),
            );
        }
        if coherent && !data.followers.is_empty() {
            // The party's own places: the save keeps the followers where they stood.
            for (follower, place) in self.hero_block.followers.iter_mut().zip(&data.followers) {
                follower.half_tile = (place.position.x, place.position.y);
                follower.direction = keep_direction(place.direction, follower.direction);
            }
            return;
        }
        let hero = &self.hero_block.hero;
        if moved || elsewhere {
            let at = hero.half_tile;
            for follower in &mut self.hero_block.followers {
                follower.half_tile = at;
            }
        }
    }

    fn patch_variables(
        &mut self,
        variables: &VariableStore,
        commons: &CommonSelves,
        text: Text,
    ) -> Vec<UnwrittenNumber> {
        let short_font_size = self.version_magic <= V200_MAGIC;
        let block = &mut self.variables;
        block.map_selves = map_selves(&block.map_selves, variables);
        let unwritten = unwritten_numbers(&block.banks, variables);
        block.banks = banks(&block.banks, variables);
        block.strings = strings(&block.strings, variables, text, short_font_size);
        block.common_ints = common_ints(&block.common_ints, commons);
        block.common_strings =
            common_strings(&block.common_strings, commons, text, short_font_size);
        unwritten
    }

    fn patch_system(&mut self, data: &SaveData, text: Text) {
        // The engine's clock is system variable 29, in seconds (or the `u32` at byte 2
        // of the `0x7D` record); it keeps no frame counter. A game that holds no variable 29 leaves both words as the base has them.
        let seconds = data.variables.system.get(&SYSTEM_PLAY_TIME).copied();
        let base_seconds = self.system.play_seconds();
        // The `0x7D` record holds the music as a text and two levels inside one run.
        if self.layout == StateLayout::Version200 {
            self.patch_v200_music(data, text);
        }
        self.patch_bgs(data, text);
        for part in &mut self.system.parts {
            match part {
                SystemPart::PlayTime(stored) => {
                    if let Some(seconds) = seconds {
                        *stored = seconds;
                    }
                }
                // The frames of the base stand while the seconds do; when they moved, the frames
                // are those that read as the seconds.
                SystemPart::PlayFrames(frames) => {
                    if let Some(seconds) = seconds
                        && base_seconds != Some(seconds)
                    {
                        *frames = seconds.saturating_mul(PLAY_FRAMES_PER_SECOND);
                    }
                }
                SystemPart::Bgm(bgm) => text.keep(bgm, &data.bgm_file),
                SystemPart::Raw(raw) => patch_system_raw(raw, data, seconds),
            }
        }
    }

    /// The background sounds playing: written over the base's when they read differently, and
    /// left as stored while they read the same (the base's number, pan and last word stay with
    /// the sound it holds).
    fn patch_bgs(&mut self, data: &SaveData, text: Text) {
        let base = self.system.bgs_channels();
        if saved_bgs(&base, text.0) == data.bgs {
            return;
        }
        let channels: Vec<BgsChannelState> = data
            .bgs
            .iter()
            .map(|(&channel, bgs)| {
                let kept = base.iter().find(|c| c.channel == channel);
                BgsChannelState {
                    channel,
                    file: kept
                        .filter(|c| c.file.text(text.0) == bgs.file)
                        .map_or_else(|| RawText::from_text(&bgs.file, text.0), |c| c.file.clone()),
                    number: bgs.number.unwrap_or(-1),
                    volume: bgs.volume,
                    pitch: bgs.pitch,
                    pan: bgs.pan,
                    extra: kept.map_or(0, |c| c.extra),
                }
            })
            .collect();
        self.system.set_bgs_channels(&channels);
    }

    /// The music of a `0x7D` record: the engine's file over the base's, with the volume and the
    /// pitch of the save that was loaded, or, for music the engine started, system variables 95
    /// and 96. Without a file and without levels from a load, the base's words stand.
    fn patch_v200_music(&mut self, data: &SaveData, text: Text) {
        let Some(stored) = self.system.bgm() else {
            return;
        };
        let file = if stored.text(text.0) == data.bgm_file {
            stored
        } else {
            RawText::from_text(&data.bgm_file, text.0)
        };
        let levels = music_levels(data).map(|(volume, pitch, _)| (volume, pitch));
        self.system.set_v200_music(file, levels);
    }

    fn patch_cdb(&mut self, data: &SaveData, text: Text) {
        let Some(records) = &data.cdb else {
            return;
        };
        let base = std::mem::take(&mut self.cdb);
        self.cdb = records
            .iter()
            .enumerate()
            .map(|(i, record)| cdb_type(record, base.get(i), text))
            .collect();
    }

    /// Writes the screen mask: the history in the record list (which the writer keeps only
    /// from `0x93`) and the flag of each picture and character, whatever the base held. The
    /// `0x7D` layout has no list, and its flags were not confirmed.
    fn patch_mask(&mut self, data: &SaveData, text: Text) {
        let Some(mask) = &data.mask else {
            return;
        };
        if self.layout == StateLayout::Version200 {
            return;
        }
        self.list = mask
            .records
            .iter()
            .map(|record| record.to_entry(text.0))
            .collect();
        for picture in &mut self.pictures {
            picture.set_mask_flag(mask.pictures.contains(&picture.id));
        }
        for character in self.characters_mut() {
            let flagged = mask.characters.contains(&character.id);
            character.set_mask_flag(flagged);
        }
    }

    fn patch_pictures(&mut self, data: &SaveData, text: Text) {
        let short_font_size = self.version_magic <= V200_MAGIC;
        let Some(shown) = &data.pictures else {
            return;
        };
        let base = std::mem::take(&mut self.pictures);
        let layout = self.layout;
        // The saved list is sorted by picture id.
        let mut shown: Vec<_> = shown.iter().collect();
        shown.sort_by_key(|picture| picture.id);
        // A picture is written over the base's picture of its id; without
        // one, over the owner's picture of the layout (Sample and v3), or
        // over the base's first picture (the UTF-8 3.x game, the one build with
        // neither).
        self.pictures = shown
            .into_iter()
            .filter_map(|picture| {
                let template = base
                    .iter()
                    .find(|p| p.id == picture.id)
                    .cloned()
                    .or_else(|| owner_template(layout))
                    .or_else(|| base.first().cloned())?;
                Some(write_picture(
                    picture,
                    &template,
                    layout,
                    text,
                    short_font_size,
                ))
            })
            .collect();
    }
}

/// The engine numbers the chip tiles from [`BASE_TILE_SLOT_OFFSET`] in every game, with
/// empty slots ahead of them when a tileset has fewer autotiles. A stream that names 15
/// autotiles holds its own 16 slots and then the chips', without those empty ones.
fn drop_padding_slots(map: &mut MapRecord) {
    let kept = map.autotile_chips.len().saturating_add(1);
    if kept < BASE_TILE_SLOT_OFFSET && BASE_TILE_SLOT_OFFSET <= map.tag_table.len() {
        map.tag_table.drain(kept..BASE_TILE_SLOT_OFFSET);
    }
}

/// How text is written: in the game's encoding.
#[derive(Debug, Clone, Copy)]
struct Text(WolfEncoding);

impl Text {
    /// `text` over `stored`, unless `stored` already reads as `text`: a
    /// string with bytes after its terminator, or one the encoding cannot
    /// round-trip, keeps the bytes it has.
    fn keep(self, stored: &mut RawText, text: &str) {
        if stored.text(self.0) != text {
            *stored = RawText::from_text(text, self.0);
        }
    }

    fn kept(self, stored: Option<&RawText>, text: &str) -> RawText {
        match stored {
            Some(stored) if stored.text(self.0) == text => stored.clone(),
            _ => RawText::from_text(text, self.0),
        }
    }
}

/// The facing out of the engine over the stored one, unless the stored one
/// reads as the same numpad direction (a stored 0 or 10 reads as none).
fn keep_direction(engine: u8, stored: i16) -> i16 {
    if numpad(stored) == engine {
        stored
    } else {
        i16::from(engine)
    }
}

/// The height off the ground (in the `0x7D` layout), the first word of the
/// run that ends with the erased flag. A short run is left as it is.
/// Writes the forced route a character is on (the flag, the route and the index), or drops the flag the base holds when it is on none, which would otherwise hold it
/// again after a load.
fn patch_route(character: &mut Character, route: Option<&SavedRoute>) {
    if let Some(flag) = character.raw_4e_56_57.bytes.get_mut(FORCED_FLAG_AT) {
        *flag = u8::from(route.is_some());
    }
    let Some(saved) = route else {
        return;
    };
    character.route_7c.bytes = saved.route.to_record();
    if let Some(word) = character
        .raw_counters
        .bytes
        .get_mut(ROUTE_INDEX_AT..ROUTE_INDEX_AT.saturating_add(2))
    {
        word.copy_from_slice(&i16::try_from(saved.index).unwrap_or(0).to_le_bytes());
    }
}

fn patch_height(character: &mut Character, height: i32) {
    if let Some(word) = character.raw_c0_ba.bytes.first_chunk_mut::<4>() {
        *word = height.to_le_bytes();
    }
}

/// Rows 1 to 3, 9 and 12 of a map event: position, graphic (sheet and map chip), facing. The id
/// is the base's, checked equal.
fn patch_event(character: &mut Character, saved: &SavedEvent, text: Text) {
    character.half_tile = saved.position;
    text.keep(&mut character.graphic, &saved.graphic);
    if let Some(tile) = saved.tile
        && let Some(word) = character.raw_44.bytes.first_chunk_mut::<4>()
    {
        *word = tile.to_le_bytes();
    }
    character.direction = keep_direction(saved.direction, character.direction);
    patch_height(
        character,
        saved.live.map_or(saved.height, |live| live.height),
    );
    // The move speed, which a route may have changed (command 29).
    if let Some(speed) = saved.move_speed.or(saved.live.map(|live| live.move_speed))
        && let Some(word) = character
            .raw_counters
            .bytes
            .get_mut(MOVE_SPEED_AT..MOVE_SPEED_AT.saturating_add(2))
    {
        word.copy_from_slice(&i16::from(speed).to_le_bytes());
    }
}

/// `n` as an index; a number no index holds (`usize` narrower than `u32`) reads as past every
/// list.
fn index_of(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// How many entries a list needs to hold index `n`.
fn entries_to_hold(n: u32) -> usize {
    index_of(n).saturating_add(1)
}

/// The self variables of map events: one entry per map id, one record per
/// event id. Records and counts at least as long as the base's.
fn map_selves(base: &[Vec<Vec<i32>>], variables: &VariableStore) -> Vec<Vec<Vec<i32>>> {
    let maps = variables
        .self_vars
        .keys()
        .map(|&(map, _)| entries_to_hold(map))
        .fold(base.len(), usize::max);
    (0..maps)
        .map(|map| {
            let stored = base.get(map).map_or(&[][..], Vec::as_slice);
            let events = variables
                .self_vars
                .keys()
                .filter(|&&(m, _)| usize::try_from(m).is_ok_and(|m| m == map))
                .map(|&(_, event)| entries_to_hold(event))
                .fold(stored.len(), usize::max);
            (0..events)
                .map(|event| {
                    let stored = stored.get(event).map_or(&[][..], Vec::as_slice);
                    let key = (
                        u32::try_from(map).unwrap_or(u32::MAX),
                        u32::try_from(event).unwrap_or(u32::MAX),
                    );
                    let Some(values) = variables.self_vars.get(&key) else {
                        // The engine holds no entry for this event: its variables read 0, as the
                        // game it is writing does. The base may be another game's save (the
                        // newest of the folder), whose variables must not leak into this one,
                        // or a read bookshelf would be gone from a new game's save.
                        return stored
                            .iter()
                            .enumerate()
                            .map(|(i, &value)| if i < SELF_VARIABLE_COUNT { 0 } else { value })
                            .collect();
                    };
                    let used = values
                        .iter()
                        .rposition(|&v| v != 0)
                        .map_or(0, |i| i.saturating_add(1));
                    let len = stored.len().max(used).min(usize::from(u8::MAX));
                    // Values past the engine's own slots are the base's.
                    (0..len)
                        .map(|i| {
                            if i < SELF_VARIABLE_COUNT {
                                values.get(i).copied().unwrap_or(0)
                            } else {
                                stored.get(i).copied().unwrap_or(0)
                            }
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}

/// The global numbers the base's banks have no place for. The length of a
/// bank is a constant of the game (E2b, "Variable bank lengths"), so a number
/// beyond a bank, or in a bank the base lacks, is lost; a zero there is what
/// a bank reads anyway.
fn unwritten_numbers(base: &[Vec<i32>], variables: &VariableStore) -> Vec<UnwrittenNumber> {
    let mut lost: Vec<_> = variables
        .globals
        .iter()
        .filter(|&(n, &value)| {
            let (bank, index) = (index_of(n / BANK_SIZE), index_of(n % BANK_SIZE));
            value != 0 && base.get(bank).is_none_or(|values| index >= values.len())
        })
        .map(|(number, _)| UnwrittenNumber {
            number,
            bank_length: base.get(index_of(number / BANK_SIZE)).map(Vec::len),
        })
        .collect();
    lost.sort_unstable_by_key(|lost| lost.number);
    lost
}

/// The global number banks, exactly as long as the base's, with the engine's
/// numbers in them.
fn banks(base: &[Vec<i32>], variables: &VariableStore) -> Vec<Vec<i32>> {
    let mut banks: Vec<Vec<i32>> = base.to_vec();
    // A number the engine no longer holds reads 0.
    for (bank, values) in (0u32..).zip(&mut banks) {
        for (index, value) in (0u32..).zip(values.iter_mut()) {
            // A number past `u32` has no id, so it reads 0 too.
            *value = global_number(bank, index)
                .and_then(|number| variables.globals.get(&number))
                .copied()
                .unwrap_or(0);
        }
    }
    banks
}

/// The global strings: as many as the base has, or up to the last one set.
fn strings(
    base: &[RawText],
    variables: &VariableStore,
    text: Text,
    short_font_size: bool,
) -> Vec<RawText> {
    let count = variables
        .strings
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(n, _)| entries_to_hold(n))
        .fold(base.len(), usize::max);
    (0..count)
        .map(|n| {
            let value = u32::try_from(n)
                .ok()
                .and_then(|n| variables.strings.get(&n))
                .map_or("", String::as_str);
            text.kept(base.get(n), &stored_markers(value, false, short_font_size))
        })
        .collect()
}

/// The common events' self numbers: a record of [`COMMON_SELF_COUNT`] for
/// each id, as Game.exe writes them. The numbers in the string slots are the
/// base's: the engine keeps strings there.
fn common_ints(base: &[Vec<i32>], commons: &CommonSelves) -> Vec<Vec<i32>> {
    let count = commons
        .iter()
        .filter(|(_, cself)| (0..COMMON_SELF_COUNT).any(|n| cself.int(n) != 0))
        .map(|(id, _)| entries_to_hold(id))
        .fold(base.len(), usize::max);
    (0..count)
        .map(|id| {
            let stored = base.get(id);
            let len = stored.map_or(COMMON_SELF_COUNT, Vec::len);
            let cself = u32::try_from(id).ok().and_then(|id| commons.get(id));
            (0..len)
                .map(|n| {
                    let engine = || cself.map_or(0, |cself| cself.int(n));
                    if COMMON_SELF_STRINGS.contains(&n) {
                        stored.and_then(|s| s.get(n)).copied().unwrap_or(0)
                    } else {
                        engine()
                    }
                })
                .collect()
        })
        .collect()
}

/// The common events' self strings: five for each id.
fn common_strings(
    base: &[Vec<RawText>],
    commons: &CommonSelves,
    text: Text,
    short_font_size: bool,
) -> Vec<Vec<RawText>> {
    let count = commons
        .iter()
        .filter(|(_, cself)| {
            COMMON_SELF_STRINGS
                .clone()
                .any(|n| !cself.string(n).is_empty())
        })
        .map(|(id, _)| entries_to_hold(id))
        .fold(base.len(), usize::max);
    (0..count)
        .map(|id| {
            let stored = base.get(id);
            let len = stored.map_or(COMMON_SELF_STRINGS.len(), Vec::len);
            let cself = u32::try_from(id).ok().and_then(|id| commons.get(id));
            (0..len)
                .map(|slot| {
                    let value = cself.map_or("", |cself| {
                        cself.string(COMMON_SELF_STRINGS.start.saturating_add(slot))
                    });
                    let value = stored_markers(value, false, short_font_size);
                    text.kept(stored.and_then(|s| s.get(slot)), &value)
                })
                .collect()
        })
        .collect()
}

/// One type of the changeable database from the engine's record; the base's
/// type of the same index supplies the bytes the engine cannot read back.
fn cdb_type(record: &DbTypeDat, base: Option<&CdbType>, text: Text) -> CdbType {
    let (ints, strings) = row_value_counts(&record.index_infos);
    let rows = record
        .rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            let stored = base.and_then(|ty| ty.rows.get(r));
            cdb_row(row, stored, ints, strings, text)
        })
        .collect();
    CdbType {
        unknown1: record.name_source,
        unknown2: (record.name_source == DATABASE_STRING_INDICATOR).then(|| {
            base.and_then(|ty| ty.unknown2.clone())
                .unwrap_or_else(|| RawText::from_text("", text.0))
        }),
        index_infos: record.index_infos.clone(),
        rows,
    }
}

/// A row of `ints` numbers and `strings` strings, as many as its type has.
fn cdb_row(
    row: &DbRawDataRow,
    stored: Option<&CdbRow>,
    ints: usize,
    strings: usize,
    text: Text,
) -> CdbRow {
    let mut numbers = row.int_values.clone();
    numbers.resize(ints, 0);
    CdbRow {
        ints: numbers,
        strings: (0..strings)
            .map(|k| {
                let value = row.string_values.get(k).map_or("", WolfString::as_str);
                text.kept(stored.and_then(|row| row.strings.get(k)), value)
            })
            .collect(),
    }
}

/// The picture a command 150 made by hand in the layout's `Game.exe` (`native_picture_templates`),
/// for a picture the base does not hold; `None` the `0x7D` one is as v2.10 starts a picture. The
/// owner's two pictures differ only in the rows the command writes, so one record serves any id.
fn owner_template(layout: StateLayout) -> Option<Picture> {
    let record = match layout {
        StateLayout::Version200 => {
            return Picture::from_record(&v200_picture(), layout).ok();
        }
        StateLayout::Version224 => SAMPLE_PICTURE,
        StateLayout::Version300Utf8 => {
            // The same record as the v2.2 one, bar the flag byte the UTF-8 3.x stream lacks.
            let mut picture = Picture::from_record(SAMPLE_PICTURE, StateLayout::Version224).ok()?;
            picture.raw_flag_37c.bytes = Vec::new();
            return Some(picture);
        }
        StateLayout::Version300 => V3_PICTURE,
    };
    Picture::from_record(record, layout).ok()
}

/// Where a picture record says which built-in shape its window draws: three words, the
/// shape, its parameter and whether it is filled. A `0x7D` record keeps them in the run after
/// its text, a later one in its effect run.
const V200_SHAPE_AT: usize = 263;
const EFFECTS_SHAPE_AT: usize = 84;

/// The shape words of a window named `name`; `None` for a picture that draws no built-in
/// shape, which the record holds as `[-1, -1, 1]`. Game.exe draws from these words without
/// reading the name again, and stops on a window whose words name no shape.
fn shape_words(name: &str) -> [i32; 3] {
    let filled = i32::from(!name.contains("FRAME"));
    if name.starts_with("<SQUARE>") {
        [0, -1, filled]
    } else if name.starts_with("<LINE>") || name.starts_with("<LINE-") {
        [1, -1, 1]
    } else if name.starts_with("<CIRCLE>") {
        [2, -1, filled]
    } else if let Some(direction) = name.strip_prefix("<TRI-") {
        let points = ["DOWN>", "LEFT>", "RIGHT>", "UP>"]
            .iter()
            .zip(1..)
            .find_map(|(to, n)| direction.starts_with(to).then_some(n));
        [3, points.unwrap_or(-1), filled]
    } else if name.len() == 15 && name.starts_with("<GRAD") {
        let digits: String = name
            .bytes()
            .enumerate()
            .filter(|&(i, byte)| matches!(i, 7..=9 | 11..=13) && byte.is_ascii_digit())
            .map(|(_, byte)| char::from(byte))
            .collect();
        let shape = if name.starts_with("<GRADY-") { 5 } else { 4 };
        [shape, digits.parse().unwrap_or(0), 1]
    } else {
        [-1, -1, 1]
    }
}

/// Writes the shape words of `picture`, over whatever the record it is written over held. A
/// built-in shape this engine does not know keeps the words the record holds.
fn write_shape(out: &mut Picture, picture: &RestoredPicture, layout: StateLayout) {
    let words = match &picture.source {
        PictureSource::Window { file, .. } => {
            let words = shape_words(file);
            if file.starts_with('<') && words == shape_words("") {
                return;
            }
            words
        }
        PictureSource::File(_) | PictureSource::Text(_) => shape_words(""),
    };
    let (run, at) = if layout == StateLayout::Version200 {
        (&mut out.raw_7d_rest.bytes, V200_SHAPE_AT)
    } else {
        (&mut out.raw_effects_50.bytes, EFFECTS_SHAPE_AT)
    };
    if let Some(run) = run.get_mut(at..at.saturating_add(12)) {
        for (slot, word) in run.as_chunks_mut::<4>().0.iter_mut().zip(words) {
            *slot = word.to_le_bytes();
        }
    }
}

/// The text of a text picture over `stored`. The stream holds it with its codes, which the
/// engine has already expanded: the base's text stays while it expands the same, else the
/// engine's is written back with its codes. Either way they go in as markers: Game.exe draws
/// this text as it stands, so a typed code would show as letters.
fn write_text(stored: &mut RawText, shown: &ExpandedText, text: Text, short_font_size: bool) {
    let base = stored.text(text.0);
    let written = if expand(&base, |_, _| None) == *shown {
        base
    } else {
        shown.to_wolf_markup()
    };
    text.keep(stored, &stored_markers(&written, true, short_font_size));
}

/// A picture from the engine's, over `template` (the base's picture of the
/// same id, or the layout's owner picture): the rows the spec names are the
/// engine's, a picture at rest at its target; the rest is the template's.
fn write_picture(
    picture: &RestoredPicture,
    template: &Picture,
    layout: StateLayout,
    text: Text,
    short_font_size: bool,
) -> Picture {
    let mut out = template.clone();
    out.clear_erased();
    out.id = picture.id;
    let look = &picture.look;
    match &picture.source {
        PictureSource::File(file) => {
            (out.is_text, out.is_window) = (0, 0);
            text.keep(&mut out.text, file);
            // A file picture keeps its sheet divisions in the window-size slot.
            let (across, down) = picture.traits.divisions;
            out.window_size = (
                i32::try_from(across.max(1)).unwrap_or(1),
                i32::try_from(down.max(1)).unwrap_or(1),
            );
        }
        PictureSource::Window {
            file,
            width,
            height,
        } => {
            (out.is_text, out.is_window) = (0, 1);
            text.keep(&mut out.text, file);
            out.window_size = (*width, *height);
        }
        PictureSource::Text(shown) => {
            (out.is_text, out.is_window) = (1, 0);
            write_text(&mut out.text, shown, text, short_font_size);
        }
    }
    write_shape(&mut out, picture, layout);
    out.pattern = picture.pattern;
    out.word_1f8 = match picture.traits.blend {
        BlendMode::Normal => 0,
        BlendMode::Add => 1,
        BlendMode::Subtract => 2,
        BlendMode::Multiply => 3,
    };
    out.set_anchor_code(match picture.traits.anchor {
        Anchor::TopLeft => 0,
        Anchor::Center => 1,
        Anchor::BottomLeft => 2,
        Anchor::TopRight => 3,
        Anchor::BottomRight => 4,
        Anchor::TopCenter => 5,
        Anchor::BottomCenter => 6,
    });
    out.set_link_to_scroll(picture.traits.link_to_scroll);
    out.position = [look.x, look.y, look.x, look.y];
    // The UTF-8 3.x game's picture on file has both opacity slots at the engine's
    // value; the owner's pictures of the other two builds, shown by command
    // 150 with 0 frames, have the start slot at 0 with the opacity at 255
    // or 100. Their start stays the template's.
    // TODO(E7c): what the start slot holds after a fade or a move is not
    // confirmed.
    if layout == StateLayout::Version300Utf8 {
        out.opacity_start = look.opacity;
    }
    // The stream's opacity is not limited to a byte, the engine's is.
    if layout == StateLayout::Version200 || template.opacity.clamp(0, 255) != look.opacity {
        out.opacity = look.opacity;
    }
    if layout == StateLayout::Version200 {
        out.opacity_start = look.opacity;
    }
    out.zoom = [
        look.zoom_width,
        look.zoom_height,
        look.zoom_width,
        look.zoom_height,
    ];
    out.angle = look.angle;
    out.angle_start = look.angle;
    out.set_rgb_color(look.color);
    // The `0x7D` `Picture::Show` tests `frames_remaining > 0`: any value up to 0 is idle
    // there. A saved idle picture holds -1 (the template's 0 for one the base lacks), which
    // stays; only a picture that was counting down is put at rest, at 0.
    // A v3 picture at rest holds 0 or -1: v3.202 stores 0 for a picture shown with 0
    // frames and -1 once a move has ended, v3.691 -1 for both. The base's value stays; a
    // picture that was counting down is put at rest at -1.
    out.frames_remaining = if layout == StateLayout::Version200 {
        template.frames_remaining.min(0)
    } else if template.frames_remaining <= 0 {
        template.frames_remaining
    } else {
        IDLE_FRAMES
    };
    match look.free_transform {
        Some(corners) => {
            out.transform = out.transform.max(1);
            // The four x, the four y, then both again.
            let xs = corners.map(|(x, _)| x);
            let ys = corners.map(|(_, y)| y);
            for (chunk, values) in out
                .corners
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip([xs, ys, xs, ys])
            {
                *chunk = values;
            }
        }
        None => out.transform = 0,
    }
    out.z_order = picture.z_order;
    out.set_auto_pattern(picture.auto_pattern);
    out.set_shift(picture.shift);
    // The UTF-8 3.x game's picture on file is a game-made one, whose word holds 10;
    // its base's stays.
    if layout != StateLayout::Version300Utf8 {
        out.set_show_order(picture.show_order);
    }
    out
}

/// The live state written into one raw run of the system block: the music levels, the
/// `0x7D` record's words, the window, message and choice fields, the follower spacing and
/// the screen tone, in that order. Each step reads the run's name; the others leave it.
fn patch_system_raw(raw: &mut Raw, data: &SaveData, seconds: Option<i32>) {
    patch_bgm_levels(raw, data);
    if raw.name == V200_SYSTEM_RUN {
        patch_v200_system_record(raw, data, seconds);
    }
    // The v2.24 and v3 layouts hold the window, message and choice variables in
    // runs of their own: the live values go in, or a load would bring back the
    // base's (the message text at the base's corner, not where the game put it).
    write_system_fields(raw.name, &mut raw.bytes, &data.variables.system);
    patch_follower_spacing(raw, data);
    if let Some(tone) = &data.screen_tone {
        patch_screen_tone(raw, tone);
    }
}

/// The other layouts hold the music's volume, pitch and pan in a run of four words after
/// its name (the third, its position, stays as the base has it).
fn patch_bgm_levels(raw: &mut Raw, data: &SaveData) {
    if raw.name == BGM_LEVELS_RUN
        && let Some(levels) = music_levels(data)
        && let Some([volume, pitch, _, pan]) = word_run_mut(&mut raw.bytes, 0, 4)
    {
        *volume = levels.0.to_le_bytes();
        *pitch = levels.1.to_le_bytes();
        if let Some(set) = levels.2 {
            *pan = set.to_le_bytes();
        }
    }
}

/// The words of the `0x7D` record ([`V200_SYSTEM_RUN`]) that carry live state: the seconds,
/// the fog, the window positions, the master volumes and the hero's shadow.
fn patch_v200_system_record(raw: &mut Raw, data: &SaveData, seconds: Option<i32>) {
    // The record holds the seconds as a `u32` at byte 2 and no frame counter; the other
    // bytes stay as the base has them.
    if let Some(seconds) = seconds
        && let Some([at]) = word_run_mut(&mut raw.bytes, V200_PLAY_SECONDS_AT, 1)
    {
        *at = seconds.max(0).to_le_bytes();
    }
    // The same record holds the live fog, system variables 61 to 65, as five `i32` from
    // byte 110 (a variable never set reads as the start-up value the template holds).
    if let Some(words) = word_run_mut(&mut raw.bytes, V200_FOG_AT, V200_FOG_VARIABLES.len()) {
        for (word, n) in words.iter_mut().zip(V200_FOG_VARIABLES) {
            *word = data.variables.system_var(n).to_le_bytes();
        }
    }
    // And the window positions, system variables 1 to 4, as the game left them: a variable
    // the engine never held stays as the base has it.
    if let Some(words) = word_run_mut(&mut raw.bytes, V200_WINDOW_AT, V200_WINDOW_VARIABLES.len()) {
        let live = words
            .iter_mut()
            .zip(V200_WINDOW_VARIABLES)
            .filter_map(|(word, n)| Some((word, data.variables.system.get(&n)?)));
        for (word, value) in live {
            *word = value.to_le_bytes();
        }
    }
    // And the other message and choice window variables, so a load finds them as the game
    // left them.
    for (n, at, field) in V200_MESSAGE_FIELDS {
        if let Some(&value) = data.variables.system.get(&n) {
            field.write(&mut raw.bytes, at, value);
        }
    }
    // And the hero's shadow, system variable 36, a 16-bit word: a variable the engine never
    // held stays as the base has it.
    if let Some(&shadow) = data.variables.system.get(&SYSTEM_HERO_SHADOW) {
        SystemField::I16.write(&mut raw.bytes, V200_HERO_SHADOW_AT, shadow);
    }
    // And the master volumes, system variables 100 to 102, right before the music's text: a
    // variable the engine never held stays as the base has it.
    if let Some(at) = v200_master_volumes_at(&raw.bytes)
        && let Some(words) = word_run_mut(&mut raw.bytes, at, V200_MASTER_VOLUME_VARIABLES.len())
    {
        let live = words
            .iter_mut()
            .zip(V200_MASTER_VOLUME_VARIABLES)
            .filter_map(|(word, n)| Some((word, data.variables.system.get(&n)?)));
        for (word, value) in live {
            *word = value.to_le_bytes();
        }
    }
}

/// System variable 37, the follower spacing, as Game.exe stores it: a 16-bit word.
fn follower_spacing_word(data: &SaveData) -> [u8; 2] {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "the 16-bit truncation is Game.exe's"
    )]
    let word = data.variables.system_var(SYSTEM_FOLLOWER_SPACING) as i16;
    word.to_le_bytes()
}

/// The follower spacing: a 16-bit word, or in a `0x7D` record.
fn patch_follower_spacing(raw: &mut Raw, data: &SaveData) {
    if raw.name == "+0x978"
        && let Some(at) = raw.bytes.get_mut(..2)
    {
        at.copy_from_slice(&follower_spacing_word(data));
    }
    if raw.name == V200_SYSTEM_RUN
        && let Some(at) = v200_follower_spacing_at(&raw.bytes)
        && let Some(word_bytes) = raw.bytes.get_mut(at..at.saturating_add(2))
    {
        word_bytes.copy_from_slice(&follower_spacing_word(data));
    }
}

/// The screen tone sits at offset 62 of the v2.00 system record and in its own run in the v2.24 and v3 layouts.
fn patch_screen_tone(raw: &mut Raw, tone: &ScreenTone) {
    if raw.name == V200_SYSTEM_RUN
        && let Some(at) = raw.bytes.get_mut(62..94)
    {
        at.copy_from_slice(&tone.to_raw());
    } else if raw.name == "+0x914 +0x926 +0x928 +0x92a +0x930 +0x932"
        && let Some(at) = raw.bytes.get_mut(..32)
    {
        at.copy_from_slice(&tone.to_raw());
    }
}

/// The volume, pitch and pan (when the save held them) the music of `data` plays at: the levels
/// of the save that was loaded, or, for music the engine started, system variables 95 and 96.
/// `None` without music or levels, so the base's words stand.
fn music_levels(data: &SaveData) -> Option<(i32, i32, Option<i32>)> {
    match data.bgm_levels {
        Some(levels) => Some((levels.volume, levels.pitch, Some(levels.pan))),
        None if !data.bgm_file.is_empty() => {
            let pitch = data.variables.system_var(SYSTEM_BGM_PITCH);
            Some((
                data.variables.system_var(SYSTEM_BGM_VOLUME),
                if pitch > 0 { pitch } else { 100 },
                None,
            ))
        }
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_stream::MESSAGE_WORDS_RUN;
    use crate::picture::{PictureLook, PictureTraits};
    use pretty_assertions::assert_eq;

    #[test]
    fn the_owner_pictures_are_records_of_their_layout() {
        for layout in [StateLayout::Version224, StateLayout::Version300] {
            let picture = owner_template(layout).unwrap();
            let record = picture.record(layout);
            assert_eq!(
                Picture::from_record(&record, layout).as_ref(),
                Ok(&picture),
                "{layout:?}"
            );
            assert_eq!(picture.show_order(), Some(0), "{layout:?}");
            // The trailing flag is set, with its 13 words.
            assert_eq!(picture.raw_flag_37c.bytes.len(), 1 + 13 * 4, "{layout:?}");
        }
        let v200 = owner_template(StateLayout::Version200).unwrap();
        assert_eq!(
            Picture::from_record(
                &v200.record(StateLayout::Version200),
                StateLayout::Version200
            ),
            Ok(v200)
        );
        // The UTF-8 3.x record is the v2.2 one without the trailing flag.
        let utf8 = owner_template(StateLayout::Version300Utf8).unwrap();
        assert!(utf8.raw_flag_37c.bytes.is_empty());
        let record = utf8.record(StateLayout::Version300Utf8);
        assert_eq!(
            Picture::from_record(&record, StateLayout::Version300Utf8),
            Ok(utf8)
        );
    }

    #[test]
    fn a_fresh_utf8_base_keeps_the_pictures_shown() {
        let shown = |id| RestoredPicture {
            auto_pattern: None,
            shift: Default::default(),
            id,
            source: PictureSource::File(format!("Picture/P{id}.png")),
            pattern: 0,
            look: PictureLook::default(),
            z_order: 0,
            show_order: 0,
            traits: PictureTraits::default(),
        };
        let data = SaveData {
            pictures: Some(vec![shown(4), shown(2)]),
            ..SaveData::default()
        };
        let layout = StateLayout::Version300Utf8;
        let mut stream = NativeStream::fresh(layout, WolfEncoding::Utf8, None).unwrap();
        assert!(stream.pictures.is_empty());
        stream.patch_pictures(&data, Text(WolfEncoding::Utf8));
        let reread = NativeStream::parse(&stream.write(), layout).unwrap();
        let ids: Vec<_> = reread.pictures.iter().map(|p| p.id).collect();
        assert_eq!(ids, [2, 4]);
        assert_eq!(
            reread.pictures[0].text.text(WolfEncoding::Utf8),
            "Picture/P2.png"
        );
    }

    /// The shift is six words `[x to, y to, x from, y from, remaining, duration]` after the
    /// colors: bytes 88 to 111 after the text in the `0x7D` layout, 40 to 63 of the later run.
    #[test]
    fn the_shift_words_are_stored_in_swapped_order() {
        use crate::picture_effect::ShiftState;
        let shift = ShiftState {
            x_from: 22,
            x_to: 11,
            y_from: 33,
            y_to: 50,
            remaining: 4,
            duration: 10,
        };
        let stored = [11, 50, 22, 33, 4, 10].map(i32::to_le_bytes).concat();
        for (layout, encoding, at) in [
            (StateLayout::Version200, WolfEncoding::ShiftJis, 88),
            (StateLayout::Version300Utf8, WolfEncoding::Utf8, 40),
        ] {
            let data = SaveData {
                pictures: Some(vec![RestoredPicture {
                    shift,
                    auto_pattern: None,
                    id: 7,
                    source: PictureSource::File("Picture/Dial.png".to_owned()),
                    pattern: 0,
                    look: PictureLook::default(),
                    z_order: 0,
                    show_order: 0,
                    traits: PictureTraits::default(),
                }]),
                ..SaveData::default()
            };
            let mut stream = NativeStream::fresh(layout, encoding, None).unwrap();
            stream.patch_pictures(&data, Text(encoding));
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            let picture = &reread.pictures[0];
            let run = if layout == StateLayout::Version200 {
                &picture.raw_7d_rest
            } else {
                &picture.raw_240_effects
            };
            assert_eq!(run.bytes[at..at + 24], stored);
            assert_eq!(picture.shift(), shift);
        }
    }

    /// A saved shift moves a loaded picture, and one still easing goes on easing.
    #[test]
    fn a_saved_shift_moves_the_loaded_picture() {
        use crate::picture::Pictures;
        use crate::picture_effect::ShiftState;
        use crate::save::NativePicture;
        let settled = ShiftState {
            x_from: 0,
            x_to: 0,
            y_from: 50,
            y_to: 50,
            remaining: 0,
            duration: 10,
        };
        let easing = ShiftState {
            x_from: 0,
            x_to: 100,
            y_from: 0,
            y_to: 0,
            remaining: 5,
            duration: 10,
        };
        for (shift, offset, after_a_frame) in
            [(settled, (0, 50), (0, 50)), (easing, (50, 0), (60, 0))]
        {
            let mut before = Pictures::new();
            before.replace([RestoredPicture {
                shift,
                auto_pattern: None,
                id: 1056,
                source: PictureSource::File("Picture/hp_Gauge.png".to_owned()),
                pattern: 0,
                look: PictureLook {
                    x: 765,
                    y: -55,
                    ..PictureLook::default()
                },
                z_order: 0,
                show_order: 0,
                traits: PictureTraits::default(),
            }]);
            let data = SaveData {
                pictures: Some(before.restorable()),
                ..SaveData::default()
            };
            let layout = StateLayout::Version200;
            let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
            stream.patch_pictures(&data, Text(WolfEncoding::ShiftJis));
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            let native = NativePicture::from_stream(&reread.pictures[0], WolfEncoding::ShiftJis);
            let mut after = Pictures::new();
            after.replace([native.restored()]);
            let picture = after.get(1056).unwrap();
            assert_eq!((picture.look.x, picture.look.y), (765, -55));
            assert_eq!(picture.effects.offset(), offset);
            after.tick();
            assert_eq!(after.get(1056).unwrap().effects.offset(), after_a_frame);
        }
    }

    /// Word 17 is, the caller line slot that holds the rank here.
    #[test]
    fn the_show_order_is_word_17_of_the_effect_run() {
        let mut picture = owner_template(StateLayout::Version224).unwrap();
        picture.set_show_order(0x0102_0304);
        assert_eq!(picture.show_order(), Some(0x0102_0304));
        assert_eq!(picture.raw_effects_50.bytes[68..72], [4, 3, 2, 1]);
        picture.raw_effects_50.bytes.truncate(10);
        picture.set_show_order(1);
        assert_eq!(picture.show_order(), None);
    }

    /// A running auto pattern is words 9 to 14 of the effect run (bytes 215 to 238 after the
    /// text in the `0x7D` layout), and a save and a load carry it on from where it was.
    #[test]
    fn a_running_auto_pattern_survives_a_save_and_a_load() {
        use crate::picture::Pictures;
        use crate::picture_effect::AutoPatternState;
        use crate::save::NativePicture;
        let running = AutoPatternState {
            first: 1,
            last: 120,
            countdown: 1,
            interval: 2,
            mode: 1,
            current: 42,
        };
        for (layout, encoding, at) in [
            (StateLayout::Version200, WolfEncoding::ShiftJis, 215),
            (StateLayout::Version300Utf8, WolfEncoding::Utf8, 36),
        ] {
            let mut before = Pictures::new();
            before.replace([RestoredPicture {
                auto_pattern: Some(running),
                shift: Default::default(),
                id: 7,
                source: PictureSource::File("Picture/Cloud.png".to_owned()),
                pattern: 0,
                look: PictureLook::default(),
                z_order: 0,
                show_order: 0,
                traits: PictureTraits::default(),
            }]);
            let data = SaveData {
                pictures: Some(before.restorable()),
                ..SaveData::default()
            };
            let mut stream = NativeStream::fresh(layout, encoding, None).unwrap();
            stream.patch_pictures(&data, Text(encoding));
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            let stored = &reread.pictures[0];
            let run = if layout == StateLayout::Version200 {
                &stored.raw_7d_rest
            } else {
                &stored.raw_effects_50
            };
            let words: Vec<i32> = run.bytes[at..at + 24]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| i32::from_le_bytes(*word))
                .collect();
            assert_eq!(words, [1, 120, 1, 2, 1, 42]);

            let native = NativePicture::from_stream(&reread.pictures[0], encoding);
            assert_eq!(native.auto_pattern, Some(running));
            let mut after = Pictures::new();
            after.replace([native.restored()]);
            assert_eq!(
                after.get(7).unwrap().effects.auto_pattern_state(),
                Some(running)
            );
            // The switch goes on from its countdown: a frame, and the pattern steps.
            after.tick();
            let stepped = after.get(7).unwrap().effects.auto_pattern_state().unwrap();
            assert_eq!((stepped.current, stepped.countdown), (43, 2));

            // A picture with no switch reads back none: the v3 words are zeroed, the `0x7D`
            // record only has its interval zeroed.
            let mut idle = reread.pictures[0].clone();
            idle.set_auto_pattern(None);
            assert_eq!(idle.auto_pattern(), None);
            let run = if layout == StateLayout::Version200 {
                &idle.raw_7d_rest
            } else {
                &idle.raw_effects_50
            };
            let expected = if layout == StateLayout::Version200 {
                [1, 120, 1, 0, 1, 42]
            } else {
                [0; 6]
            };
            assert_eq!(
                run.bytes[at..at + 24],
                expected.map(i32::to_le_bytes).concat()
            );
        }
    }

    #[test]
    fn the_duration_is_the_owners_per_layout() {
        let duration = |layout| owner_template(layout).unwrap().duration;
        assert_eq!(duration(StateLayout::Version224), 1);
        assert_eq!(duration(StateLayout::Version300), 0);
    }

    #[test]
    fn an_event_the_session_never_ran_reads_zero_whatever_the_base_held() {
        // Map 0 event 0 and map 1 event 1 hold values in the base (the newest save of the
        // folder, not this game's); only map 1 event 1 ran this session.
        let base = vec![vec![vec![7, 0, 3]], vec![vec![], vec![9]]];
        let mut variables = VariableStore::new();
        let mut ran = [0; SELF_VARIABLE_COUNT];
        ran[0] = 5;
        variables.self_vars.insert((1, 1), ran);
        let patched = map_selves(&base, &variables);
        assert_eq!(
            patched[0],
            vec![vec![0, 0, 0]],
            "the unvisited map is the session's zeros, with the base's length"
        );
        assert_eq!(patched[1][0], Vec::<i32>::new());
        assert_eq!(patched[1][1], vec![5], "the visited event is the session's");
    }

    #[test]
    fn the_base_keeps_the_slots_past_the_engines_own() {
        let mut stored = vec![1; SELF_VARIABLE_COUNT + 2];
        stored[SELF_VARIABLE_COUNT + 1] = 42;
        let base = vec![vec![stored]];
        let patched = map_selves(&base, &VariableStore::new());
        let mut expected = vec![0; SELF_VARIABLE_COUNT + 2];
        expected[SELF_VARIABLE_COUNT] = 1;
        expected[SELF_VARIABLE_COUNT + 1] = 42;
        assert_eq!(patched[0][0], expected);
    }

    #[test]
    fn a_stored_direction_stays_while_it_reads_as_the_engines() {
        assert_eq!(keep_direction(2, 2), 2);
        assert_eq!(keep_direction(0, 0), 0);
        // The engine's 0 reads as "no facing": a stored 12 does too.
        assert_eq!(keep_direction(0, 12), 12);
        assert_eq!(keep_direction(6, 2), 6);
    }

    #[test]
    fn a_string_keeps_its_bytes_while_it_reads_as_the_same_text() {
        let text = Text(WolfEncoding::Utf8);
        let mut stored = RawText(b"ab\0cd\0".to_vec());
        text.keep(&mut stored, "ab");
        assert_eq!(stored.0, b"ab\0cd\0");
        text.keep(&mut stored, "xy");
        assert_eq!(stored.0, b"xy\0");
    }

    #[test]
    fn the_saved_screen_tone_is_written_into_the_system_block() {
        use crate::screen::ScreenTone;
        let mut tone = ScreenTone::default();
        tone.change([100, 50, -100], 30);
        let data = SaveData {
            screen_tone: Some(tone),
            ..SaveData::default()
        };
        let text = Text(WolfEncoding::ShiftJis);
        for layout in [
            StateLayout::Version200,
            StateLayout::Version224,
            StateLayout::Version300,
        ] {
            let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
            stream.patch_system(&data, text);
            let written = stream.system.parts.iter().find_map(|part| match part {
                SystemPart::Raw(raw) if raw.name.starts_with("0x7D system record") => {
                    raw.bytes.get(62..94).and_then(ScreenTone::from_raw)
                }
                SystemPart::Raw(raw) if raw.name == "+0x914 +0x926 +0x928 +0x92a +0x930 +0x932" => {
                    ScreenTone::from_raw(&raw.bytes)
                }
                _ => None,
            });
            assert_eq!(written, Some(tone), "{layout:?}");
        }
        // Without a saved tone, the base's stands.
        let mut base =
            NativeStream::fresh(StateLayout::Version224, WolfEncoding::ShiftJis, None).unwrap();
        let before = base.clone();
        base.patch_system(&SaveData::default(), text);
        assert_eq!(base.system, before.system);
    }

    #[test]
    fn the_follower_spacing_is_written_into_the_0x978_word() {
        let text = Text(WolfEncoding::ShiftJis);
        for layout in [StateLayout::Version224, StateLayout::Version300] {
            let mut data = SaveData::default();
            data.variables.system.insert(SYSTEM_FOLLOWER_SPACING, -7);
            let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
            stream.patch_system(&data, text);
            assert_eq!(
                stream
                    .system
                    .system_variables()
                    .into_iter()
                    .find(|&(n, _)| n == SYSTEM_FOLLOWER_SPACING),
                Some((SYSTEM_FOLLOWER_SPACING, -7)),
                "{layout:?}"
            );
            // The word is 16 bits wide: a larger value truncates.
            data.variables
                .system
                .insert(SYSTEM_FOLLOWER_SPACING, 0x1_0005);
            stream.patch_system(&data, text);
            assert_eq!(
                stream
                    .system
                    .system_variables()
                    .into_iter()
                    .find(|&(n, _)| n == SYSTEM_FOLLOWER_SPACING),
                Some((SYSTEM_FOLLOWER_SPACING, 5)),
                "{layout:?}"
            );
        }
    }

    #[test]
    fn the_hero_shadow_is_a_16_bit_word_of_every_layout() {
        let text = Text(WolfEncoding::ShiftJis);
        // Where each layout keeps it: byte 1 of the message words, byte 131 of the
        // `0x7D` record, right before system variable 15.
        for (layout, run, at) in [
            (StateLayout::Version200, V200_SYSTEM_RUN, 131),
            (StateLayout::Version224, "message", 1),
            (StateLayout::Version300, "message", 1),
        ] {
            let word = |stream: &NativeStream| {
                stream.system.parts.iter().find_map(|part| match part {
                    SystemPart::Raw(raw)
                        if raw.name == run
                            || (run == "message" && raw.name == MESSAGE_WORDS_RUN) =>
                    {
                        raw.bytes.get(at..at + 2).map(<[u8]>::to_vec)
                    }
                    _ => None,
                })
            };
            let held = |stream: &NativeStream| {
                stream
                    .system
                    .system_variables()
                    .into_iter()
                    .find(|&(n, _)| n == SYSTEM_HERO_SHADOW)
                    .map(|(_, value)| value)
            };
            let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
            assert_eq!(held(&stream), Some(0), "the {layout:?} template");
            // A variable the engine never held stays as the base has it.
            assert!(stream.system.set_system_variable(SYSTEM_HERO_SHADOW, 6));
            stream.patch_system(&SaveData::default(), text);
            assert_eq!(held(&stream), Some(6), "{layout:?}");
            for (set, want) in [(1_i32, 1_i16), (-2, -2), (0x1_00FF, 255)] {
                let mut data = SaveData::default();
                data.variables.system.insert(SYSTEM_HERO_SHADOW, set);
                stream.patch_system(&data, text);
                assert_eq!(
                    word(&stream),
                    Some(want.to_le_bytes().to_vec()),
                    "{layout:?}"
                );
                let reread = NativeStream::parse(&stream.write(), layout).unwrap();
                assert_eq!(held(&reread), Some(i32::from(want)), "{layout:?}");
            }
        }
    }

    #[test]
    fn the_window_message_and_choice_variables_are_written_into_the_system_block() {
        // A game that moves the message text (a window of pictures of its own) saves with the text
        // where it put it: the base's corner would bring the text back outside the window.
        let text = Text(WolfEncoding::ShiftJis);
        let held = [
            (1, 130),
            (2, 386),
            (3, -1),
            (4, 140),
            (5, 320),
            (6, 137),
            (7, 4),
            (8, 22),
            (14, 1),
            (15, 9),
            (16, 7),
            (17, 3),
            (18, 4),
            (19, 5),
        ];
        for layout in [StateLayout::Version224, StateLayout::Version300] {
            let mut data = SaveData::default();
            data.variables.system.extend(held);
            let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
            stream.patch_system(&data, text);
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            let read: std::collections::HashMap<u32, i32> =
                reread.system.system_variables().into_iter().collect();
            for (n, value) in held {
                assert_eq!(read.get(&n), Some(&value), "{layout:?} variable {n}");
            }
        }
        // A variable the engine never held stays as the base has it.
        let mut base =
            NativeStream::fresh(StateLayout::Version300, WolfEncoding::ShiftJis, None).unwrap();
        let before = base.system.system_variables();
        base.patch_system(&SaveData::default(), text);
        assert_eq!(base.system.system_variables(), before);
    }

    #[test]
    fn the_follower_spacing_is_written_into_the_0x954_word_of_a_0x7d_record() {
        let text = Text(WolfEncoding::ShiftJis);
        let spacing = |stream: &NativeStream| {
            stream
                .system
                .system_variables()
                .into_iter()
                .find(|&(n, _)| n == SYSTEM_FOLLOWER_SPACING)
                .map(|(_, v)| v)
        };
        for (set, want) in [(4, 4), (2, 2), (-7, -7), (0x1_0005, 5)] {
            let mut data = SaveData::default();
            data.variables.system.insert(SYSTEM_FOLLOWER_SPACING, set);
            let mut stream =
                NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
            stream.patch_system(&data, text);
            assert_eq!(spacing(&stream), Some(want));
            let reread = NativeStream::parse(&stream.write(), StateLayout::Version200).unwrap();
            assert_eq!(spacing(&reread), Some(want));
        }
    }

    #[test]
    fn a_0x7d_save_holds_the_music_the_engine_plays() {
        let text = Text(WolfEncoding::ShiftJis);
        let mut data = SaveData {
            bgm_file: "BGM/town.ogg".to_owned(),
            ..SaveData::default()
        };
        data.variables.system.insert(SYSTEM_BGM_VOLUME, 70);
        data.variables.system.insert(SYSTEM_BGM_PITCH, 110);
        let mut stream =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
        stream.patch_system(&data, text);
        let reread = NativeStream::parse(&stream.write(), StateLayout::Version200).unwrap();
        assert_eq!(
            reread.system.bgm().map(|b| b.text(WolfEncoding::ShiftJis)),
            Some("BGM/town.ogg".to_owned())
        );
        let levels = reread.system.bgm_levels().unwrap();
        assert_eq!((levels.volume, levels.pitch), (70, 110));
        // Music the engine stopped empties the text and leaves the base's words.
        let mut stopped =
            NativeStream::fresh(StateLayout::Version200, WolfEncoding::ShiftJis, None).unwrap();
        let base = stopped.system.bgm_levels();
        stopped.patch_system(&SaveData::default(), text);
        assert_eq!(stopped.system.bgm().map(|b| b.0), Some(vec![0]));
        assert_eq!(stopped.system.bgm_levels(), base);
    }

    #[test]
    fn a_save_of_the_other_layouts_holds_the_music_levels_the_engine_plays() {
        let text = Text(WolfEncoding::Utf8);
        let mut data = SaveData {
            bgm_file: "BGM/town.ogg".to_owned(),
            ..SaveData::default()
        };
        data.variables.system.insert(SYSTEM_BGM_VOLUME, 90);
        data.variables.system.insert(SYSTEM_BGM_PITCH, 110);
        for layout in [StateLayout::Version224, StateLayout::Version300Utf8] {
            let mut stream = NativeStream::fresh(layout, WolfEncoding::Utf8, None).unwrap();
            let base = stream.system.bgm_levels().unwrap();
            stream.patch_system(&data, text);
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            let levels = reread.system.bgm_levels().unwrap();
            assert_eq!((levels.volume, levels.pitch), (90, 110), "{layout:?}");
            assert_eq!(levels.pan, base.pan, "{layout:?}: pan untouched");
        }
    }

    #[test]
    fn a_window_record_says_which_shape_it_draws() {
        assert_eq!(shape_words("<SQUARE>"), [0, -1, 1]);
        assert_eq!(shape_words("<SQUARE>FRAME"), [0, -1, 0]);
        assert_eq!(shape_words("<LINE>"), [1, -1, 1]);
        assert_eq!(shape_words("<CIRCLE>"), [2, -1, 1]);
        assert_eq!(shape_words("<TRI-RIGHT>"), [3, 3, 1]);
        assert_eq!(shape_words("<GRADX-744-400>"), [4, 744_400, 1]);
        assert_eq!(shape_words("<GRADY-999-111>"), [5, 999_111, 1]);
        assert_eq!(shape_words("SystemFile/Window.png"), [-1, -1, 1]);
    }

    #[test]
    fn every_layout_writes_the_shape_where_its_record_keeps_it() {
        let window = RestoredPicture {
            auto_pattern: None,
            shift: Default::default(),
            id: 7,
            source: PictureSource::Window {
                file: "<CIRCLE>".to_owned(),
                width: 10,
                height: 10,
            },
            pattern: 0,
            look: PictureLook::default(),
            z_order: 0,
            show_order: 0,
            traits: PictureTraits::default(),
        };
        for layout in [
            StateLayout::Version200,
            StateLayout::Version224,
            StateLayout::Version300,
            StateLayout::Version300Utf8,
        ] {
            let mut record = owner_template(layout).expect("a template");
            write_shape(&mut record, &window, layout);
            let held = if layout == StateLayout::Version200 {
                &record.raw_7d_rest.bytes[V200_SHAPE_AT..V200_SHAPE_AT + 12]
            } else {
                &record.raw_effects_50.bytes[EFFECTS_SHAPE_AT..EFFECTS_SHAPE_AT + 12]
            };
            let words: Vec<i32> = held
                .as_chunks::<4>()
                .0
                .iter()
                .map(|word| i32::from_le_bytes(*word))
                .collect();
            assert_eq!(words, [2, -1, 1], "{layout:?}");
        }
    }

    #[test]
    fn a_0x7d_save_holds_the_pictures_the_engine_shows() {
        let look = PictureLook {
            x: 12,
            y: -34,
            opacity: 128,
            zoom_width: 150,
            zoom_height: 75,
            angle: 90,
            free_transform: Some([(1, 2), (3, 4), (5, 6), (7, 8)]),
            ..PictureLook::default()
        };
        let shown = |id, source| RestoredPicture {
            auto_pattern: None,
            shift: Default::default(),
            id,
            source,
            pattern: 3,
            look,
            z_order: 0,
            show_order: 0,
            traits: PictureTraits::default(),
        };
        let data = SaveData {
            pictures: Some(vec![
                shown(5, PictureSource::File("Picture/B.png".to_owned())),
                shown(
                    2,
                    PictureSource::Window {
                        file: "Picture/W.png".to_owned(),
                        width: 64,
                        height: 32,
                    },
                ),
            ]),
            ..SaveData::default()
        };
        let layout = StateLayout::Version200;
        let mut stream = NativeStream::fresh(layout, WolfEncoding::ShiftJis, None).unwrap();
        stream.patch_pictures(&data, Text(WolfEncoding::ShiftJis));
        let reread = NativeStream::parse(&stream.write(), layout).unwrap();
        assert_eq!(reread.pictures.len(), 2);
        let ids: Vec<_> = reread.pictures.iter().map(|p| p.id).collect();
        assert_eq!(ids, [2, 5]);
        let window = &reread.pictures[0];
        assert_eq!((window.is_text, window.is_window), (0, 1));
        assert_eq!(window.window_size, (64, 32));
        assert_eq!(window.text.text(WolfEncoding::ShiftJis), "Picture/W.png");
        let file = &reread.pictures[1];
        assert_eq!((file.is_text, file.is_window), (0, 0));
        assert_eq!(file.text.text(WolfEncoding::ShiftJis), "Picture/B.png");
        for p in &reread.pictures {
            assert_eq!(p.position[..2], [12, -34]);
            assert_eq!((p.pattern, p.opacity, p.frames_remaining), (3, 128, 0));
            assert_eq!(p.zoom[..2], [150, 75]);
            assert_eq!(p.angle, 90);
            assert_eq!(p.transform, 1);
            assert_eq!(p.corners[..8], [1, 3, 5, 7, 2, 4, 6, 8]);
        }
        // A picture of a text and one without a free transform.
        let plain = SaveData {
            pictures: Some(vec![RestoredPicture {
                auto_pattern: None,
                shift: Default::default(),
                id: 1,
                source: PictureSource::File("Picture/C.png".to_owned()),
                pattern: 1,
                look: PictureLook::default(),
                z_order: 0,
                show_order: 0,
                traits: PictureTraits::default(),
            }]),
            ..SaveData::default()
        };
        stream.patch_pictures(&plain, Text(WolfEncoding::ShiftJis));
        let reread = NativeStream::parse(&stream.write(), layout).unwrap();
        assert_eq!(reread.pictures.len(), 1);
        assert_eq!(reread.pictures[0].transform, 0);
    }

    /// A loaded `0x7D` picture written again is the base's record: an idle picture holds
    /// -1 in `frames_remaining` (`raw_7d_rest[28..32]`), which the writer used to turn
    /// into 0. One that was counting down is put at rest, at 0.
    #[test]
    fn an_idle_0x7d_picture_written_again_keeps_its_frames_remaining() {
        use crate::save::NativePicture;
        let encoding = WolfEncoding::ShiftJis;
        let layout = StateLayout::Version200;
        let mut base = owner_template(layout).unwrap();
        base.frames_remaining = IDLE_FRAMES;
        let restored = NativePicture::from_stream(&base, encoding).restored();
        let written = write_picture(&restored, &base, layout, Text(encoding), false);
        assert_eq!(written, base);
        assert_eq!(written.record(layout), base.record(layout));
        base.frames_remaining = 12;
        let moving = write_picture(&restored, &base, layout, Text(encoding), false);
        assert_eq!(moving.frames_remaining, 0);
    }

    /// A loaded v3.202 (`0x8C`) picture shown with 0 frames holds 0 in `frames_remaining`, one
    /// whose move ended -1; written again, each keeps its value. One that was counting down
    /// is put at rest at -1.
    #[test]
    fn an_idle_v3_picture_written_again_keeps_its_frames_remaining() {
        use crate::save::NativePicture;
        let encoding = WolfEncoding::ShiftJis;
        let layout = StateLayout::Version224;
        let mut base = owner_template(layout).unwrap();
        for idle in [0, IDLE_FRAMES] {
            base.frames_remaining = idle;
            let restored = NativePicture::from_stream(&base, encoding).restored();
            let written = write_picture(&restored, &base, layout, Text(encoding), false);
            assert_eq!(written.frames_remaining, idle);
        }
        base.frames_remaining = 3;
        let restored = NativePicture::from_stream(&base, encoding).restored();
        let moving = write_picture(&restored, &base, layout, Text(encoding), false);
        assert_eq!(moving.frames_remaining, IDLE_FRAMES);
    }

    /// A text picture a game saved is written again byte for byte; one an earlier version
    /// wrote with its codes as typed goes out with the original's markers.
    #[test]
    fn the_codes_of_a_text_picture_are_saved_as_markers() {
        use crate::save::NativePicture;
        let encoding = WolfEncoding::ShiftJis;
        for (layout, short, size) in [
            (StateLayout::Version200, true, "\x01\x04\x03\x17\x01"),
            (StateLayout::Version200, false, "\x01\x05\x03\x0e\x17\x01"),
            (StateLayout::Version224, false, "\x01\x05\x03\x0e\x17\x01"),
        ] {
            let stored = format!("{size}\x01\x05\x16\x0e\x0e\x0f Hall");
            let mut base = owner_template(layout).unwrap();
            (base.is_text, base.is_window) = (1, 0);
            base.text = RawText::from_text(&stored, encoding);
            let restored = NativePicture::from_stream(&base, encoding).restored();
            let written = write_picture(&restored, &base, layout, Text(encoding), short);
            assert_eq!(written.text, base.text, "{layout:?}");
            // The engine's text alone gives the same bytes.
            let mut empty = base.clone();
            empty.text = RawText::from_text("", encoding);
            let fresh = write_picture(&restored, &empty, layout, Text(encoding), short);
            assert_eq!(fresh.text, base.text, "{layout:?}");
            let mut typed = base.clone();
            typed.text = RawText::from_text("\\f[9]\\i[1] Hall", encoding);
            let repaired = write_picture(&restored, &typed, layout, Text(encoding), short);
            assert_eq!(repaired.text, base.text, "{layout:?}");
        }
    }

    /// Blend and anchor survive a patch and a reread in every picture layout
    /// (`0x7D`, `0x80`, `0x9E`, `0xA0`), and a stream that holds the defaults
    /// reads back as the defaults.
    #[test]
    fn the_blend_and_the_anchor_of_a_picture_survive_every_layout() {
        use crate::save::NativePicture;
        let encoding = WolfEncoding::ShiftJis;
        let cases = [
            (BlendMode::Multiply, Anchor::Center),
            (BlendMode::Add, Anchor::BottomRight),
            (BlendMode::Subtract, Anchor::BottomCenter),
            (BlendMode::Normal, Anchor::TopRight),
        ];
        for layout in [
            StateLayout::Version200,
            StateLayout::Version224,
            StateLayout::Version300Utf8,
            StateLayout::Version300,
        ] {
            let pictures = cases
                .iter()
                .zip(1..)
                .map(|(&(blend, anchor), id)| RestoredPicture {
                    auto_pattern: None,
                    shift: Default::default(),
                    id,
                    source: PictureSource::File("Picture/B.png".to_owned()),
                    pattern: 0,
                    look: PictureLook::default(),
                    z_order: 0,
                    show_order: 0,
                    traits: PictureTraits {
                        blend,
                        anchor,
                        ..PictureTraits::default()
                    },
                })
                .collect();
            let data = SaveData {
                pictures: Some(pictures),
                ..SaveData::default()
            };
            let mut stream = NativeStream::fresh(layout, encoding, None).unwrap();
            stream.patch_pictures(&data, Text(encoding));
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            assert_eq!(reread.pictures.len(), cases.len(), "{layout:?}");
            for (picture, &(blend, anchor)) in reread.pictures.iter().zip(&cases) {
                let restored = NativePicture::from_stream(picture, encoding).restored();
                assert_eq!(restored.traits.blend, blend, "{layout:?}");
                assert_eq!(restored.traits.anchor, anchor, "{layout:?}");
            }
            // The run keeps its length and the two bytes before the anchor.
            let template = owner_template(layout).unwrap();
            for picture in &reread.pictures {
                let (a, b) = (
                    &picture.raw_310_311_300.bytes,
                    &template.raw_310_311_300.bytes,
                );
                assert_eq!((a.len(), &a[..2]), (b.len(), &b[..2]), "{layout:?}");
            }
        }
    }

    /// The background sounds playing survive a patch and a reread in every layout, are written
    /// again byte for byte when unchanged, and clear when they stopped.
    #[test]
    fn the_background_sounds_playing_survive_every_layout() {
        use crate::save::SavedBgs;
        let encoding = WolfEncoding::ShiftJis;
        let sound = |file: &str, volume, number| SavedBgs {
            file: file.to_owned(),
            volume,
            pitch: 90,
            pan: 0,
            number,
        };
        for layout in [
            StateLayout::Version200,
            StateLayout::Version224,
            StateLayout::Version300Utf8,
            StateLayout::Version300,
        ] {
            let mut stream = NativeStream::fresh(layout, encoding, None).unwrap();
            let silent = stream.write();
            let none = SaveData::default();
            stream.patch_system(&none, Text(encoding));
            assert_eq!(
                stream.write(),
                silent,
                "{layout:?}: nothing playing, nothing written"
            );

            // A `0x7D` record holds channel 0 only.
            let mut bgs = std::collections::BTreeMap::from([(0, sound("SE/[SE]ka.ogg", 70, None))]);
            if layout != StateLayout::Version200 {
                bgs.insert(3, sound("BGS/rain.ogg", 55, Some(2)));
            }
            let data = SaveData {
                bgs: bgs.clone(),
                ..SaveData::default()
            };
            stream.patch_system(&data, Text(encoding));
            let written = stream.write();
            let reread = NativeStream::parse(&written, layout).unwrap();
            assert_eq!(
                saved_bgs(&reread.system.bgs_channels(), encoding),
                bgs,
                "{layout:?}"
            );
            // The same sounds again change nothing.
            let mut again = reread;
            again.patch_system(&data, Text(encoding));
            assert_eq!(
                again.write(),
                written,
                "{layout:?}: unchanged is byte-exact"
            );

            // Stopped: the sounds go, and the stream holds none.
            again.patch_system(&none, Text(encoding));
            let reread = NativeStream::parse(&again.write(), layout).unwrap();
            assert_eq!(reread.system.bgs_channels().len(), 0, "{layout:?}");
        }
    }

    /// A file picture's sheet divisions go into the window-size slot and come back with its
    /// pattern in every picture layout; a window or text picture restores undivided.
    #[test]
    fn the_divisions_of_a_file_picture_survive_every_layout() {
        use crate::save::NativePicture;
        let encoding = WolfEncoding::ShiftJis;
        for layout in [
            StateLayout::Version200,
            StateLayout::Version224,
            StateLayout::Version300Utf8,
            StateLayout::Version300,
        ] {
            let shown = |id, source, divisions| RestoredPicture {
                auto_pattern: None,
                shift: Default::default(),
                id,
                source,
                pattern: 2,
                look: PictureLook::default(),
                z_order: 0,
                show_order: 0,
                traits: PictureTraits {
                    divisions,
                    ..PictureTraits::default()
                },
            };
            let sheet = || PictureSource::File("Picture/S.png".to_owned());
            let window = PictureSource::Window {
                file: "Picture/W.png".to_owned(),
                width: 64,
                height: 32,
            };
            let data = SaveData {
                pictures: Some(vec![
                    shown(1, sheet(), (1, 7)),
                    shown(2, sheet(), (3, 4)),
                    shown(3, window, (1, 1)),
                    shown(4, PictureSource::Text(expand("day", |_, _| None)), (1, 1)),
                ]),
                ..SaveData::default()
            };
            let mut stream = NativeStream::fresh(layout, encoding, None).unwrap();
            stream.patch_pictures(&data, Text(encoding));
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            let sizes: Vec<_> = reread.pictures.iter().map(|p| p.window_size).collect();
            assert_eq!(sizes[..3], [(1, 7), (3, 4), (64, 32)], "{layout:?}");
            let restored: Vec<_> = reread
                .pictures
                .iter()
                .map(|p| NativePicture::from_stream(p, encoding).restored())
                .map(|p| (p.id, p.pattern, p.traits.divisions))
                .collect();
            assert_eq!(
                restored,
                [
                    (1, 2, (1, 7)),
                    (2, 2, (3, 4)),
                    (3, 2, (1, 1)),
                    (4, 2, (1, 1))
                ],
                "{layout:?}"
            );
        }
    }

    /// "Link to scroll" survives a patch and a reread in every picture layout, set and unset,
    /// and the byte after it in the run stays as the template holds it.
    #[test]
    fn the_link_to_scroll_flag_of_a_picture_survives_every_layout() {
        use crate::save::NativePicture;
        let encoding = WolfEncoding::ShiftJis;
        for layout in [
            StateLayout::Version200,
            StateLayout::Version224,
            StateLayout::Version300Utf8,
            StateLayout::Version300,
        ] {
            let pictures = [(1, true), (2, false)]
                .into_iter()
                .map(|(id, link_to_scroll)| RestoredPicture {
                    auto_pattern: None,
                    shift: Default::default(),
                    id,
                    source: PictureSource::File("Picture/L.png".to_owned()),
                    pattern: 0,
                    look: PictureLook::default(),
                    z_order: 0,
                    show_order: 0,
                    traits: PictureTraits {
                        link_to_scroll,
                        ..PictureTraits::default()
                    },
                })
                .collect();
            let data = SaveData {
                pictures: Some(pictures),
                ..SaveData::default()
            };
            let mut stream = NativeStream::fresh(layout, encoding, None).unwrap();
            stream.patch_pictures(&data, Text(encoding));
            let reread = NativeStream::parse(&stream.write(), layout).unwrap();
            let linked: Vec<_> = reread
                .pictures
                .iter()
                .map(|p| NativePicture::from_stream(p, encoding).restored())
                .map(|p| (p.id, p.traits.link_to_scroll))
                .collect();
            assert_eq!(linked, [(1, true), (2, false)], "{layout:?}");
            let template = owner_template(layout).unwrap();
            for picture in &reread.pictures {
                assert_eq!(
                    picture.raw_2fe_2ff.bytes.get(1),
                    template.raw_2fe_2ff.bytes.get(1),
                    "{layout:?}"
                );
            }
        }
    }

    #[test]
    fn the_link_to_scroll_flag_edits_only_its_first_byte() {
        let mut picture = owner_template(StateLayout::Version224).unwrap();
        picture.raw_2fe_2ff.bytes = vec![0, 9];
        picture.set_link_to_scroll(true);
        assert_eq!(picture.raw_2fe_2ff.bytes, [1, 9]);
        assert!(picture.link_to_scroll());
        picture.raw_2fe_2ff.bytes = Vec::new();
        assert!(!picture.link_to_scroll());
        picture.set_link_to_scroll(false);
        assert_eq!(picture.raw_2fe_2ff.bytes, [0, 0]);
    }

    #[test]
    fn the_anchor_code_edits_only_its_two_bytes() {
        let mut picture = owner_template(StateLayout::Version224).unwrap();
        picture.raw_310_311_300.bytes = vec![7, 8, 0, 0];
        picture.set_anchor_code(-2);
        assert_eq!(picture.raw_310_311_300.bytes, [7, 8, 0xFE, 0xFF]);
        assert_eq!(picture.anchor_code(), -2);
    }

    #[test]
    fn a_picture_written_over_an_erased_record_is_not_erased() {
        let mut picture = owner_template(StateLayout::Version224).unwrap();
        picture.raw_310_311_300.bytes = vec![1, 1, 3, 0];
        picture.clear_erased();
        assert!(!picture.is_erased());
        assert_eq!(picture.raw_310_311_300.bytes, [0, 0, 3, 0]);
    }

    #[test]
    fn a_picture_is_erasing_by_the_first_byte_of_the_run_alone() {
        let mut picture = owner_template(StateLayout::Version224).unwrap();
        for (bytes, erasing) in [
            (vec![1, 0, 3, 0], true),
            (vec![0, 0, 3, 0], false),
            (vec![0, 1, 3, 0], false),
            (Vec::new(), false),
        ] {
            picture.raw_310_311_300.bytes = bytes.clone();
            assert_eq!(picture.is_erasing(), erasing, "{bytes:?}");
        }
    }

    #[test]
    fn a_picture_written_over_an_erasing_record_is_not_erasing() {
        let mut picture = owner_template(StateLayout::Version224).unwrap();
        picture.raw_310_311_300.bytes = vec![1, 0, 3, 7];
        picture.clear_erased();
        assert_eq!(picture.raw_310_311_300.bytes, [0, 0, 3, 7]);
    }
}
