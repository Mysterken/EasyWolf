// crates/wolf-core/src/native_patch.rs
//! Writing the engine's state over a Game.exe state stream
//! (E.2 and E.3).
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

use wolf_parsers::database::DATABASE_STRING_INDICATOR;
use wolf_parsers::text::{WolfEncoding, WolfString};
use wolf_parsers::{DbRawDataRow, DbTypeDat};

use crate::native_stream::{
    CdbRow, CdbType, Character, NativeStream, Picture, RawText, SystemPart,
};
use crate::picture::{PictureSource, RestoredPicture};
use crate::save::{
    MapTiles, PLAY_FRAMES_PER_SECOND, SYSTEM_PLAY_TIME, SaveData, SavedEvent, StateLayout, numpad,
};
use crate::text_codes::expand;
use crate::variables::{
    COMMON_SELF_COUNT, COMMON_SELF_STRINGS, CommonSelves, SELF_VARIABLE_COUNT, VariableStore,
};

/// Of a picture that is not moving.
const IDLE_FRAMES: i32 = -1;

/// The banks Game.exe's variable ids address, and the numbers in one.
const BANK_COUNT: usize = 10;
const BANK_SIZE: u32 = 100_000;

/// Why a base stream cannot be written over with the engine's state. The
/// writer then leaves the snapshot to the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchRefusal {
    /// The base is a save of another map than the game's.
    Map { base: i32, game: u32 },
    /// The map's events are not the base's: the characters of a save are
    /// matched to the live ones by id, in order.
    EventIds,
    /// The engine's tiles are not the size of the base's map.
    TileSize,
}

impl NativeStream {
    /// Writes the engine's state over this stream: the map id, camera, tiles
    /// and the id, position, graphic and facing of each map event, the hero
    /// and the followers, the variable block, the music and the play time,
    /// the changeable database and the pictures (E.3). Nothing changes when
    /// the base cannot take the state.
    pub fn patch(&mut self, data: &SaveData, encoding: WolfEncoding) -> Result<(), PatchRefusal> {
        if i64::from(self.map.id) != i64::from(data.map_id) {
            return Err(PatchRefusal::Map {
                base: self.map.id,
                game: data.map_id,
            });
        }
        let same_events = self.map.events.len() == data.events.len()
            && self
                .map
                .events
                .iter()
                .zip(&data.events)
                .all(|(event, saved)| event.character.id == saved.id);
        if !same_events {
            return Err(PatchRefusal::EventIds);
        }
        if let Some(tiles) = &data.tiles
            && (tiles.size != self.map.size || tiles.ids.len() != self.map.tiles.len())
        {
            return Err(PatchRefusal::TileSize);
        }
        let text = Text(encoding);
        self.patch_map(data, text);
        self.patch_hero(data, text);
        self.patch_variables(&data.variables, &data.common_selves, text);
        self.patch_system(data, text);
        self.patch_cdb(data, text);
        self.patch_pictures(data, text);
        Ok(())
    }

    fn patch_map(&mut self, data: &SaveData, text: Text) {
        if let Some(camera) = data.camera {
            self.map.camera = camera;
        }
        if let Some(MapTiles { ids, .. }) = &data.tiles {
            self.map.tiles.clone_from(ids);
        }
        for (event, saved) in self.map.events.iter_mut().zip(&data.events) {
            patch_event(&mut event.character, saved, text);
        }
    }

    fn patch_hero(&mut self, data: &SaveData, text: Text) {
        let hero = &mut self.hero_block.hero;
        let (x, y) = data.position;
        let tile = |half: i32| half.div_euclid(2);
        if (tile(hero.half_tile.0), tile(hero.half_tile.1)) != (x, y) {
            hero.half_tile = (x.saturating_mul(2), y.saturating_mul(2));
        }
        hero.direction = keep_direction(data.direction, hero.direction);
        text.keep(&mut hero.graphic, data.party.sprite(0));
        let at = hero.half_tile;
        // The engine does not move the followers: they stand on the hero's
        // tile, with the sprite of their party slot.
        for (slot, follower) in (1..).zip(&mut self.hero_block.followers) {
            follower.half_tile = at;
            text.keep(&mut follower.graphic, data.party.sprite(slot));
        }
    }

    fn patch_variables(&mut self, variables: &VariableStore, commons: &CommonSelves, text: Text) {
        let block = &mut self.variables;
        block.map_selves = map_selves(&block.map_selves, variables);
        block.banks = banks(&block.banks, variables);
        block.strings = strings(&block.strings, variables, text);
        block.common_ints = common_ints(&block.common_ints, commons);
        block.common_strings = common_strings(&block.common_strings, commons, text);
    }

    fn patch_system(&mut self, data: &SaveData, text: Text) {
        let seconds = data
            .variables
            .system
            .get(&SYSTEM_PLAY_TIME)
            .copied()
            .unwrap_or(0);
        for part in &mut self.system.parts {
            match part {
                // The engine counts seconds, the stream frames: the frames of
                // the base stand while they read as the same seconds.
                SystemPart::PlayFrames(frames) => {
                    if (*frames).max(0) / PLAY_FRAMES_PER_SECOND != seconds {
                        *frames = seconds.saturating_mul(PLAY_FRAMES_PER_SECOND);
                    }
                }
                SystemPart::Bgm(bgm) => text.keep(bgm, &data.bgm_file),
                SystemPart::Raw(_) => {}
            }
        }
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

    fn patch_pictures(&mut self, data: &SaveData, text: Text) {
        let Some(shown) = &data.pictures else {
            return;
        };
        // Only the Wolf game build has a picture record on file, so only it
        // can be written from; the others keep none.
        if self.layout != StateLayout::a Wolf game {
            self.pictures.clear();
            return;
        }
        let base = std::mem::take(&mut self.pictures);
        let Some(fallback) = base.first() else {
            return;
        };
        self.pictures = shown
            .iter()
            .map(|picture| {
                let template = base.iter().find(|p| p.id == picture.id);
                write_picture(picture, template.unwrap_or(fallback), text)
            })
            .collect();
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

/// Rows 1 to 3, 9 and 12 of a map event: position, graphic, facing. The id
/// is the base's, checked equal.
fn patch_event(character: &mut Character, saved: &SavedEvent, text: Text) {
    character.half_tile = saved.position;
    text.keep(&mut character.graphic, &saved.graphic);
    character.direction = keep_direction(saved.direction, character.direction);
}

/// The self variables of map events: one entry per map id, one record per
/// event id. Records and counts at least as long as the base's.
fn map_selves(base: &[Vec<Vec<i32>>], variables: &VariableStore) -> Vec<Vec<Vec<i32>>> {
    let maps = variables
        .self_vars
        .keys()
        .map(|&(map, _)| map as usize + 1)
        .fold(base.len(), usize::max);
    (0..maps)
        .map(|map| {
            let stored = base.get(map).map_or(&[][..], Vec::as_slice);
            let events = variables
                .self_vars
                .keys()
                .filter(|&&(m, _)| m as usize == map)
                .map(|&(_, event)| event as usize + 1)
                .fold(stored.len(), usize::max);
            (0..events)
                .map(|event| {
                    let stored = stored.get(event).map_or(&[][..], Vec::as_slice);
                    let key = (
                        u32::try_from(map).unwrap_or(u32::MAX),
                        u32::try_from(event).unwrap_or(u32::MAX),
                    );
                    let Some(values) = variables.self_vars.get(&key) else {
                        return Vec::new();
                    };
                    let used = values.iter().rposition(|&v| v != 0).map_or(0, |i| i + 1);
                    let len = stored.len().max(used).min(usize::from(u8::MAX));
                    // Values past the engine's own slots are the base's.
                    (0..len)
                        .map(|i| {
                            if i < SELF_VARIABLE_COUNT {
                                values[i]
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

/// The global number banks: as many as the base has, each at least as long
/// as the base's and as the highest number set.
fn banks(base: &[Vec<i32>], variables: &VariableStore) -> Vec<Vec<i32>> {
    let mut banks: Vec<Vec<i32>> = base.to_vec();
    for (&n, &value) in &variables.globals {
        let (bank, index) = ((n / BANK_SIZE) as usize, (n % BANK_SIZE) as usize);
        if bank >= BANK_COUNT {
            continue;
        }
        if banks.len() <= bank {
            if value == 0 {
                continue;
            }
            banks.resize(bank + 1, Vec::new());
        }
        let bank = &mut banks[bank];
        if bank.len() <= index {
            if value == 0 {
                continue;
            }
            bank.resize(index + 1, 0);
        }
        bank[index] = value;
    }
    // A number the engine no longer holds reads 0.
    for (bank, values) in (0u32..).zip(&mut banks) {
        for (index, value) in (0u32..).zip(values.iter_mut()) {
            if !variables.globals.contains_key(&(bank * BANK_SIZE + index)) {
                *value = 0;
            }
        }
    }
    banks
}

/// The global strings: as many as the base has, or up to the last one set.
fn strings(base: &[RawText], variables: &VariableStore, text: Text) -> Vec<RawText> {
    let count = variables
        .strings
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(&n, _)| n as usize + 1)
        .fold(base.len(), usize::max);
    (0..count)
        .map(|n| {
            let value = u32::try_from(n)
                .ok()
                .and_then(|n| variables.strings.get(&n))
                .map_or("", String::as_str);
            text.kept(base.get(n), value)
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
        .map(|(id, _)| id as usize + 1)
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
fn common_strings(base: &[Vec<RawText>], commons: &CommonSelves, text: Text) -> Vec<Vec<RawText>> {
    let count = commons
        .iter()
        .filter(|(_, cself)| {
            COMMON_SELF_STRINGS
                .clone()
                .any(|n| !cself.string(n).is_empty())
        })
        .map(|(id, _)| id as usize + 1)
        .fold(base.len(), usize::max);
    (0..count)
        .map(|id| {
            let stored = base.get(id);
            let len = stored.map_or(COMMON_SELF_STRINGS.len(), Vec::len);
            let cself = u32::try_from(id).ok().and_then(|id| commons.get(id));
            (0..len)
                .map(|slot| {
                    let value =
                        cself.map_or("", |cself| cself.string(COMMON_SELF_STRINGS.start + slot));
                    text.kept(stored.and_then(|s| s.get(slot)), value)
                })
                .collect()
        })
        .collect()
}

/// One type of the changeable database from the engine's record; the base's
/// type of the same index supplies the bytes the engine cannot read back.
fn cdb_type(record: &DbTypeDat, base: Option<&CdbType>, text: Text) -> CdbType {
    let ints = record
        .index_infos
        .iter()
        .filter(|&&info| info < wolf_parsers::database::FIELD_STRING_BASE)
        .count();
    let strings = record.index_infos.len() - ints;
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
        unknown1: record.unknown1,
        unknown2: (record.unknown1 == DATABASE_STRING_INDICATOR).then(|| {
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

/// A picture from the engine's, over `template` (the base's picture of the
/// same id, or the one picture on file): the rows the spec names are the
/// engine's, a picture at rest at its target; the rest is the template's.
fn write_picture(picture: &RestoredPicture, template: &Picture, text: Text) -> Picture {
    let mut out = template.clone();
    out.id = picture.id;
    let look = &picture.look;
    match &picture.source {
        PictureSource::File(file) => {
            (out.is_text, out.is_window) = (0, 0);
            text.keep(&mut out.text, file);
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
            // The stream holds the text with its codes, which the engine has
            // already expanded: the base's text stays while it expands the
            // same.
            let stored = out.text.text(text.0);
            if PictureSource::Text(expand(&stored, |_, _| None)) != picture.source {
                out.text = RawText::from_text(&shown.plain(), text.0);
            }
        }
    }
    out.pattern = picture.pattern;
    out.position = [look.x, look.y, look.x, look.y];
    out.opacity_start = look.opacity;
    // The stream's opacity is not limited to a byte, the engine's is.
    if template.opacity.clamp(0, 255) != look.opacity {
        out.opacity = look.opacity;
    }
    out.zoom = [
        look.zoom_width,
        look.zoom_height,
        look.zoom_width,
        look.zoom_height,
    ];
    out.angle = look.angle;
    out.angle_start = look.angle;
    out.frames_remaining = IDLE_FRAMES;
    match look.free_transform {
        Some(corners) => {
            out.transform = out.transform.max(1);
            for (i, &(x, y)) in corners.iter().enumerate() {
                out.corners[i] = x;
                out.corners[4 + i] = y;
                out.corners[8 + i] = x;
                out.corners[12 + i] = y;
            }
        }
        None => out.transform = 0,
    }
    out.z_order = picture.z_order;
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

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
}
