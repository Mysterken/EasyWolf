//! The v2.00 layout of the stream: its head, map record, system scan and characters.

use super::*;

impl<'a> StateReader<'a> {
    /// The records of a `0x7D` stream up to the end of the followers, in the
    /// order of the v2 game's reader: the map record,
    /// the system record, the variable store, then
    /// the party (the hero, the follower count, the followers).
    /// There are no header maps. The record readers test the version magic
    /// before each field later builds added; at `0x7D` every such field is
    /// present.
    pub(super) fn v200_head(&mut self) -> Result<StreamHead, StateError> {
        let map = self.v200_map()?;
        let system = self.v200_system()?;
        let variables = self.variable_block()?;
        let (hero, followers) = self.party(Self::v200_character, |c| c.id)?;
        Ok(StreamHead {
            header_maps: HeaderMaps::default(),
            map,
            system,
            variables,
            hero,
            followers,
        })
    }
}

impl<'a> StateReader<'a> {
    /// The map record of a `0x7D` stream: the id, the camera,
    /// the width and the height, the tiles of three layers, the base chip
    /// name, the auto-tile chip names, the tile tag table and the map
    /// events, then 11 words and the vector.
    /// Unlike the later layouts, the tiles have no `-1` marker.
    pub(super) fn v200_map(&mut self) -> Result<MapRecord, StateError> {
        let id = self.i32()?;
        let camera = (self.i32()?, self.i32()?);
        let size = (self.non_negative()?, self.non_negative()?, V200_LAYERS);
        let tile_count = [size.0, size.1, size.2]
            .into_iter()
            .try_fold(1usize, |area, side| {
                area.checked_mul(usize::try_from(side).ok()?)
            })
            .ok_or(StateError::Truncated)?;
        let mut tiles = self.words_vec(tile_count)?;
        // An all-zero grid is how the writer keeps an omitted one in a record
        // that has no marker for it.
        let tiles_from_map_file = tile_count > 0 && tiles.iter().all(|&tile| tile == 0);
        if tiles_from_map_file {
            tiles.clear();
        }
        let tileset_chip = self.text32()?;
        let mut autotile_chips = Vec::new();
        for _ in 0..V200_AUTOTILES {
            autotile_chips.push(self.text32()?);
        }
        let tag_table = self.vec32()?;
        let mut events = Vec::new();
        for _ in 0..self.count()? {
            events.push(MapEvent {
                character: self.v200_character()?,
                tail: None,
            });
        }
        let raw_1eb0 = self.raw(V200_WORDS_RUN, 11 * 4)?;
        let raw_1e98 = self.capture(V200_VECTOR_RUN, false, Self::skip_vec32)?;
        Ok(MapRecord {
            id,
            camera,
            size,
            tiles,
            tiles_from_map_file,
            tileset_chip,
            autotile_chips,
            tag_table,
            events,
            raw_1eb0,
            raw_1e98,
        })
    }

    /// The system record of a `0x7D` stream (the object), kept as one run: its fields are not decoded.
    pub(super) fn v200_system(&mut self) -> Result<SystemBlock, StateError> {
        let raw = self.capture(V200_SYSTEM_RUN, true, Self::v200_system_walk)?;
        Ok(SystemBlock {
            parts: vec![SystemPart::Raw(raw)],
        })
    }

    /// The fields of the system record of a `0x7D` stream: fixed fields, a
    /// vector of strings and one of words, then fields and `u16`-length
    /// strings.
    ///
    /// Under the version magic `0x7F` the record holds one more `i32`. Under `0x80` it ends
    /// in eight more bytes, a word and a zero word ([`V200_LATE_SYSTEM_TAIL`]). See
    /// [`Self::for_build`] for the saves that hold neither.
    pub(super) fn v200_system_walk(&mut self) -> Result<(), StateError> {
        self.v200_system_scan().map(drop)?;
        if !self.v200_extra {
            return Ok(());
        }
        if self.version_magic == V220_MAGIC {
            self.skip(V220_SYSTEM_WORD)?;
        } else if self.v200_late && self.rest.get(4..8) == V200_LATE_SYSTEM_TAIL.get(4..) {
            self.skip(V200_LATE_SYSTEM_TAIL.len())?;
        }
        Ok(())
    }

    /// Walks the record as [`Self::v200_system_walk`] does and returns how many bytes follow
    /// the start of the music's text, the first of the two `u16`-length strings
    /// of the music's entry.
    pub(super) fn v200_system_scan(&mut self) -> Result<(usize, usize), StateError> {
        // Two bytes, six words, the next run of words and 18 more bytes,
        // then the remaining system words.
        self.skip(2 + 4 * 6 + 4 * 9 + 0x12 + 2 + 2 + 6 + 2 + 2 + 4 * 9)?;
        //
        self.skip(1 + 2 + 4 + 4 + 2 * 4 + 4 * 3 + 1 + 4 * 5 + 1)?;
        // strings, `i32` lengths.
        for _ in 0..self.count()? {
            self.skip_text32()?;
        }
        self.skip_vec32()?;
        // then (system variable 37, an `i16`).
        self.skip(4 * 11)?;
        let spacing_rest = self.rest.len();
        self.skip(2)?;
        // then.
        self.skip_text16()?;
        self.skip_text16()?;
        self.skip_words(4)?;
        //
        let music_rest = self.rest.len();
        for _ in 0..2 {
            self.skip_text16()?;
            self.skip_words(3)?;
        }
        //
        self.skip_text16()?;
        self.skip_text16()?;
        self.skip(2)?;
        // then.
        for _ in 0..3 {
            self.skip_text16()?;
        }
        self.skip_words(3)?;
        Ok((music_rest, spacing_rest))
    }

    /// A character of the `0x7D` layout: a map event, the hero
    /// or a follower. Its runs are kept in the fields of the later layouts
    /// that hold the same members of the object ([`Character::write_0x7d`]);
    /// the fields those builds added are empty.
    pub(super) fn v200_character(&mut self) -> Result<Character, StateError> {
        let id = self.i32()?;
        let half_tile = (self.i32()?, self.i32()?);
        // then (`u8`, the erased flag the Erase Event command
        // sets).
        let raw_c0_ba = self.raw(names::MF_C4_BE, 4 + 1)?;
        let raw_getters = self.raw(names::GETTERS, 0)?;
        //
        let raw_44 = self.raw(names::MF_W24, 4)?;
        let graphic = self.text16()?;
        //(`i16` each).
        let raw_48_4a = self.raw(names::MF_W44_46, 2 + 2)?;
        let direction = self.i16()?;
        // An `i16` and two bytes.
        let raw_4e_56_57 = self.raw(names::MF_W4A_50_51, 2 + 1 + 1)?;
        // Move routes.
        let route_7c = self.capture(names::ROUTE_7C, false, Self::move_route)?;
        let route_90 = self.capture(names::ROUTE_90, false, Self::move_route)?;
        // Four `i16` words, then an `i16` (the
        // index of the move route command to run next) and a few
        // more fields. The index sits at [`ROUTE_INDEX_AT`], as the
        // later layouts' route pointer does.
        let raw_counters = self.raw(names::MF_COUNTERS, 2 * 4 + 2 + 2 + 3)?;
        // The vector.
        let raw_c4 = self.capture(names::MF_VECTOR_C8, false, Self::skip_vec32)?;
        //
        let raw_a8_words = self.raw(names::MF_TAIL, 2 + 4 * 4 + 4)?;
        let empty = |this: &mut Self, name| this.raw(name, 0);
        Ok(Character {
            id,
            half_tile,
            raw_c0_ba,
            raw_getters,
            raw_44,
            graphic,
            raw_48_4a,
            direction,
            raw_4e_56_57,
            route_7c,
            route_90,
            raw_counters,
            raw_c4,
            raw_a8_words,
            strings_08: empty(self, names::STRINGS_08)?,
            raw_144_50: empty(self, names::W144_50)?,
            maps_1a4: empty(self, names::MAPS_1A4)?,
            raw_78: empty(self, names::W78)?,
            kind: 0,
            raw_interpreter: empty(self, names::INTERPRETER)?,
            raw_11c: empty(self, names::W11C)?,
            raw_flag_d8: empty(self, names::FLAG_D8)?,
        })
    }
}
