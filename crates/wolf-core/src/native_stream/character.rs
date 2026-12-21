//! The characters of the stream (hero, followers, map events), the header maps and the
//! map record, and their read and write.

use super::*;
use crate::picture::AttachLayer;

/// The attachment slot each of the four integer maps holds, in stream order.
const ATTACH_SLOTS: [AttachLayer; 4] = [
    AttachLayer::UnderCharacters,
    AttachLayer::BehindCharacter,
    AttachLayer::InFrontOfCharacter,
    AttachLayer::PictureLayer,
];

/// Where the mask flag is in the run.
const MASK_FLAG_AT: usize = 4;

impl Character {
    /// Whether the screen mask clips the character: the byte, after the
    /// word that opens its run. The `0x7D` record keeps none.
    #[must_use]
    pub fn mask_flag(&self) -> bool {
        self.raw_144_50
            .bytes
            .get(MASK_FLAG_AT)
            .is_some_and(|&byte| byte != 0)
    }

    /// Writes [`Self::mask_flag`], where the record has the byte.
    pub fn set_mask_flag(&mut self, on: bool) {
        if let Some(byte) = self.raw_144_50.bytes.get_mut(MASK_FLAG_AT) {
            *byte = u8::from(on);
        }
    }

    /// The pictures attached to the character: the four integer maps of a build from `0x93`,
    /// one per slot, of picture ID to the "no map zoom" flag. An earlier record holds none.
    #[must_use]
    pub fn attachments(&self) -> Vec<(AttachLayer, i32, bool)> {
        let mut words = self
            .maps_1a4
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| i32::from_le_bytes(*word));
        // The number of maps comes first.
        words.next();
        let mut attached = Vec::new();
        for layer in ATTACH_SLOTS {
            for _ in 0..words.next().unwrap_or(0).max(0) {
                let (Some(picture), Some(flag)) = (words.next(), words.next()) else {
                    return attached;
                };
                attached.push((layer, picture, flag != 0));
            }
        }
        attached
    }

    /// Writes [`Self::attachments`], where the record has the maps. A record that already
    /// holds the same ones keeps its bytes.
    pub fn set_attachments(&mut self, attached: &[(AttachLayer, i32, bool)]) {
        if self.maps_1a4.bytes.is_empty() {
            return;
        }
        let ordered = |mut list: Vec<(AttachLayer, i32, bool)>| {
            list.sort_unstable_by_key(|&(layer, picture, _)| (layer, picture));
            list
        };
        let wanted = ordered(attached.to_vec());
        if ordered(self.attachments()) == wanted {
            return;
        }
        let mut bytes = CHARACTER_INT_MAPS.to_le_bytes().to_vec();
        for slot in ATTACH_SLOTS {
            let held: Vec<_> = wanted.iter().filter(|(layer, ..)| *layer == slot).collect();
            bytes.extend(u32::try_from(held.len()).unwrap_or(u32::MAX).to_le_bytes());
            for &&(_, picture, no_map_zoom) in &held {
                bytes.extend(picture.to_le_bytes());
                bytes.extend(i32::from(no_map_zoom).to_le_bytes());
            }
        }
        self.maps_1a4.bytes = bytes;
    }

    /// The hero or a follower of a game that has never been saved
    /// ([`NativeStream::fresh`]): at the origin, facing 2, with no graphic.
    /// Every row is the value all the slot saves of the three builds share;
    /// `pattern` is (the hero's and the followers' differ)
    /// and `flag_block` the trailing flag, empty in the `0x9B` layout.
    pub(super) fn fresh(
        id: i32,
        layout: StateLayout,
        encoding: WolfEncoding,
        pattern: [u8; 4],
        flag_block: &[u8],
    ) -> Self {
        let raw = |name, bytes: &[u8]| Raw {
            name,
            bytes: bytes.to_vec(),
            text: false,
        };
        // A move route at rest: the default settings, no commands.
        const ROUTE: [u8; 10] = [3, 3, 3, 0, 3, 2, 0, 0, 0, 0];
        let graphic = RawText::from_text("", encoding);
        // `i16` count 1: key 0 and the graphic's name, which is empty.
        let mut strings_08 = vec![1, 0, 0, 0, 0, 0];
        strings_08.extend(
            u16::try_from(graphic.0.len())
                .unwrap_or(u16::MAX)
                .to_le_bytes(),
        );
        strings_08.extend(&graphic.0);
        Self {
            id,
            half_tile: (0, 0),
            raw_c0_ba: raw(names::C0_BA, &[0; 5]),
            raw_getters: raw(
                names::GETTERS,
                if layout.has_extended_characters() {
                    &[0; 8]
                } else {
                    &[]
                },
            ),
            raw_44: raw(names::TILE, &[0xff; 4]),
            graphic,
            raw_48_4a: raw(names::OPACITY, &[0xff, 0, 0, 0]),
            direction: 2,
            raw_4e_56_57: raw(names::PATTERN, &pattern),
            route_7c: raw(names::ROUTE_7C, &ROUTE),
            route_90: raw(names::ROUTE_90, &ROUTE),
            raw_counters: raw(
                names::COUNTERS,
                &[0, 0, 3, 0, 6, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
            raw_c4: raw(names::VECTOR_C4, &[0; 4]),
            raw_a8_words: raw(
                names::A8_WORDS,
                &[
                    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
                    0, 0, 0, 0, 0, 0, 0, 0,
                ],
            ),
            strings_08: Raw {
                name: names::STRINGS_08,
                bytes: strings_08,
                text: true,
            },
            raw_144_50: raw(
                names::W144_50,
                &[
                    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0,
                ],
            ),
            // The leading 4, then the four integer maps, each empty.
            maps_1a4: raw(
                names::MAPS_1A4,
                &[4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
            raw_78: raw(names::W78, &[0; 4]),
            kind: 0,
            raw_interpreter: raw(names::INTERPRETER, &[]),
            raw_11c: raw(names::W11C, &[0; 4]),
            raw_flag_d8: raw(names::FLAG_D8, flag_block),
        }
    }

    /// The hero or a follower of a `0x7D` game that has never been saved: the
    /// rows [`Self::fresh`] sets, in the shorter record of that build. Every
    /// run is the value the party has in the owner's `System.sav`, but for
    /// the erased flag, which that file holds uninitialized memory in.
    pub(super) fn fresh_v200(id: i32, encoding: WolfEncoding, pattern: [u8; 4]) -> Self {
        let raw = |name, bytes: &[u8]| Raw {
            name,
            bytes: bytes.to_vec(),
            text: false,
        };
        // A move route at rest: the default settings, no commands.
        const ROUTE: [u8; 10] = [3, 3, 3, 0, 3, 2, 0, 0, 0, 0];
        // The original is 1 and is 2, the rest of the run zero.
        const TAIL: [u8; 22] = [
            1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0,
        ];
        Self {
            id,
            half_tile: (0, 0),
            raw_c0_ba: raw(names::MF_C4_BE, &[0; 5]),
            raw_getters: raw(names::GETTERS, &[]),
            raw_44: raw(names::MF_W24, &[0xff; 4]),
            graphic: RawText::from_text("", encoding),
            raw_48_4a: raw(names::MF_W44_46, &[0xff, 0, 0, 0]),
            direction: 2,
            raw_4e_56_57: raw(names::MF_W4A_50_51, &pattern),
            route_7c: raw(names::ROUTE_7C, &ROUTE),
            route_90: raw(names::ROUTE_90, &ROUTE),
            raw_counters: raw(
                names::MF_COUNTERS,
                &[0, 0, 3, 0, 6, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0],
            ),
            raw_c4: raw(names::MF_VECTOR_C8, &[0; 4]),
            raw_a8_words: raw(names::MF_TAIL, &TAIL),
            strings_08: raw(names::STRINGS_08, &[]),
            raw_144_50: raw(names::W144_50, &[]),
            maps_1a4: raw(names::MAPS_1A4, &[]),
            raw_78: raw(names::W78, &[]),
            kind: 0,
            raw_interpreter: raw(names::INTERPRETER, &[]),
            raw_11c: raw(names::W11C, &[]),
            raw_flag_d8: raw(names::FLAG_D8, &[]),
        }
    }

    /// Whether the character stands where a save does not change it: no move
    /// route and no running page.
    pub fn at_rest(&self) -> bool {
        let routes_empty = |route: &Raw| route.bytes.get(6..10) == Some(&[0, 0, 0, 0][..]);
        routes_empty(&self.route_7c) && routes_empty(&self.route_90) && self.kind != 1
    }

    /// The runs of the character in stream order, for a report.
    pub fn pieces(&self) -> Vec<Piece> {
        pieces(|w| self.write(w))
    }

    /// The character as a `0x7D` stream stores it, the shorter
    /// record of that build: its runs sit in the fields of the later layouts
    /// that hold the same object members, the fields of what the later builds
    /// added are empty, and there is no kind word.
    pub(super) fn write_0x7d(&self, w: &mut StreamWriter) {
        w.mark("id", false, |w| w.i32(self.id));
        w.mark("half-tile x", false, |w| w.i32(self.half_tile.0));
        w.mark("half-tile y", false, |w| w.i32(self.half_tile.1));
        w.raw(&self.raw_c0_ba);
        w.raw(&self.raw_44);
        w.mark("graphic", true, |w| w.text16(&self.graphic));
        w.raw(&self.raw_48_4a);
        w.mark("direction", false, |w| w.i16(self.direction));
        w.raw(&self.raw_4e_56_57);
        w.raw(&self.route_7c);
        w.raw(&self.route_90);
        w.raw(&self.raw_counters);
        w.raw(&self.raw_c4);
        w.raw(&self.raw_a8_words);
    }

    pub(super) fn write(&self, w: &mut StreamWriter) {
        w.mark("id", false, |w| w.i32(self.id));
        w.mark("half-tile x", false, |w| w.i32(self.half_tile.0));
        w.mark("half-tile y", false, |w| w.i32(self.half_tile.1));
        w.raw(&self.raw_c0_ba);
        w.raw_len(&self.raw_getters, Gates::getters_len);
        w.raw(&self.raw_44);
        w.mark("graphic", true, |w| w.text16(&self.graphic));
        w.raw(&self.raw_48_4a);
        w.mark("direction", false, |w| w.i16(self.direction));
        w.raw(&self.raw_4e_56_57);
        w.raw(&self.route_7c);
        w.raw(&self.route_90);
        w.raw(&self.raw_counters);
        w.raw(&self.raw_c4);
        w.raw_len(&self.raw_a8_words, Gates::a8_words_len);
        w.raw(&self.strings_08);
        w.raw_len(&self.raw_144_50, Gates::w144_50_len);
        self.write_int_maps(w);
        w.raw_len(&self.raw_78, Gates::raw_78_len);
        if w.holds(Gates::kind) {
            w.mark("kind", false, |w| w.i32(self.kind));
            w.raw(&self.raw_interpreter);
        }
        w.raw_len(&self.raw_11c, Gates::raw_11c_len);
        w.flag_run(&self.raw_flag_d8, Gates::flag_d8);
    }

    /// The four integer maps, for a build from `0x93`. A record read from an earlier build
    /// holds none: the leading 4 and four empty maps stand in (as held for a writer without
    /// gates).
    fn write_int_maps(&self, w: &mut StreamWriter) {
        if !w.holds(Gates::int_maps) {
            return;
        }
        if !self.maps_1a4.bytes.is_empty() || w.gates.is_none() {
            return w.raw(&self.maps_1a4);
        }
        w.mark(self.maps_1a4.name, false, |w| {
            w.words(&[CHARACTER_INT_MAPS, 0, 0, 0, 0]);
        });
    }
}

impl HeaderMaps {
    pub(super) fn write(&self, w: &mut StreamWriter) {
        for map in [&self.by_key, &self.by_name] {
            w.count(map.len());
            for entry in map {
                match &entry.key {
                    HeaderKey::Key(key) => w.u32(*key),
                    HeaderKey::Name(name) => w.text32(name),
                }
                w.u16(u16::try_from(entry.groups.len()).unwrap_or(u16::MAX));
                for group in &entry.groups {
                    w.u16(u16::try_from(group.len()).unwrap_or(u16::MAX));
                    w.words(group);
                }
            }
        }
    }
}

impl MapRecord {
    /// The map zoom the 11 words hold; `None` when the run is not 11 words (a
    /// hand-built stream) or holds a zoom of no size (below 1 %, which command 290 never stores).
    pub fn map_zoom(&self) -> Option<MapZoom> {
        let mut words = [0_i32; 11];
        let (chunks, remainder) = self.raw_1eb0.bytes.as_chunks::<4>();
        if chunks.len() != words.len() || !remainder.is_empty() {
            return None;
        }
        for (word, chunk) in words.iter_mut().zip(chunks) {
            *word = i32::from_le_bytes(*chunk);
        }
        let zoom = MapZoom::from_raw_words(words);
        // Words 4 and 10: the target zoom and the zoom shown.
        (words[4] >= 1 && words[10] >= 1).then_some(zoom)
    }

    /// Puts `zoom` in the 11 words.
    pub fn set_map_zoom(&mut self, zoom: &MapZoom) {
        self.raw_1eb0.bytes = zoom
            .to_raw_words()
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
    }

    /// The map record of a `0x7D` stream: the width and the
    /// height, three layers of tiles with no `-1` marker, 15 auto-tile chip
    /// names, and the events as `0x7D` characters with no tail.
    pub(super) fn write_0x7d(&self, w: &mut StreamWriter) {
        w.i32(self.id);
        w.i32(self.camera.0);
        w.i32(self.camera.1);
        w.u32(self.size.0);
        w.u32(self.size.1);
        if self.tiles.is_empty() {
            // The `0x7D` record has no `-1` marker to omit the grid with: a
            // map whose grid is read from its file keeps its length as zeros,
            // which `v200_map` reads back as omitted.
            let count = usize::try_from(self.size.0)
                .unwrap_or(0)
                .saturating_mul(usize::try_from(self.size.1).unwrap_or(0))
                .saturating_mul(usize::try_from(V200_LAYERS).unwrap_or(0));
            for _ in 0..count {
                w.i32(0);
            }
        } else {
            w.words(&self.tiles);
        }
        w.text32(&self.tileset_chip);
        for chip in &self.autotile_chips {
            w.text32(chip);
        }
        w.vec32(&self.tag_table);
        w.count(self.events.len());
        for event in &self.events {
            event.character.write_0x7d(w);
        }
        w.raw(&self.raw_1eb0);
        w.raw(&self.raw_1e98);
    }

    pub(super) fn write(&self, w: &mut StreamWriter) {
        w.i32(self.id);
        w.i32(self.camera.0);
        w.i32(self.camera.1);
        w.u32(self.size.0);
        w.u32(self.size.1);
        if w.holds(Gates::map_layers) {
            w.u32(self.size.2);
        }
        if self.tiles_from_map_file {
            w.i32(-1);
        } else {
            w.words(&self.tiles);
        }
        w.text32(&self.tileset_chip);
        for chip in &self.autotile_chips {
            w.text32(chip);
        }
        w.vec32(&self.tag_table);
        w.count(self.events.len());
        // A writer with gates writes the tail its build holds (a clear flag for an event that
        // has none) and no other; one without writes the tail held.
        let gated_tail = w.gates.map(Gates::event_tail);
        for event in &self.events {
            event.character.write(w);
            match (&event.tail, gated_tail) {
                (_, Some(false)) | (None, None) => {}
                (None, Some(true)) => w.u8(0),
                (Some(tail), _) => {
                    w.u8(tail.flag);
                    if tail.flag != 0 {
                        w.text16(&tail.name);
                    }
                }
            }
        }
        w.raw(&self.raw_1eb0);
        w.raw(&self.raw_1e98);
    }
}

impl<'a> StateReader<'a> {
    /// The two keyed maps of vectors that open the stream, empty (and not read) for a build
    /// that does not write them.
    pub(super) fn gated_header_maps(&mut self) -> Result<HeaderMaps, StateError> {
        if self.gates().header_maps() {
            self.header_maps()
        } else {
            Ok(HeaderMaps::default())
        }
    }

    /// The two keyed maps of vectors that open the stream.
    pub(super) fn header_maps(&mut self) -> Result<HeaderMaps, StateError> {
        let mut maps = HeaderMaps::default();
        for named in [false, true] {
            let mut entries = Vec::new();
            for _ in 0..self.count()? {
                let key = if named {
                    HeaderKey::Name(self.text32()?)
                } else {
                    HeaderKey::Key(self.u32()?)
                };
                let mut groups = Vec::new();
                for _ in 0..self.u16()? {
                    let inner = usize::from(self.u16()?);
                    groups.push(self.words_vec(inner)?);
                }
                entries.push(HeaderEntry { key, groups });
            }
            if named {
                maps.by_name = entries;
            } else {
                maps.by_key = entries;
            }
        }
        Ok(maps)
    }

    /// The map record.
    pub(super) fn map_record(&mut self) -> Result<MapRecord, StateError> {
        let id = self.i32()?;
        let camera = (self.i32()?, self.i32()?);
        let size = (
            self.non_negative()?,
            self.non_negative()?,
            if self.gates().map_layers() {
                self.non_negative()?
            } else {
                GATED_MAP_LAYERS
            },
        );
        let tile_count = [size.0, size.1, size.2]
            .into_iter()
            .try_fold(1usize, |area, side| {
                area.checked_mul(usize::try_from(side).ok()?)
            })
            .ok_or(StateError::Truncated)?;
        // The reader peeks one word: a `-1` is a marker followed by no tiles, any
        // other word is the first tile.
        let tiles_from_map_file = self.peek_i32()? == -1;
        let tiles = if tiles_from_map_file {
            self.i32()?;
            Vec::new()
        } else {
            self.words_vec(tile_count)?
        };
        // The base chip name and the 31 auto-tile chip names, then the tile
        // tag table.
        let tileset_chip = self.text32()?;
        let mut autotile_chips = Vec::new();
        for _ in 0..31 {
            autotile_chips.push(self.text32()?);
        }
        let tag_table = self.vec32()?;
        let mut events = Vec::new();
        for _ in 0..self.count()? {
            let character = self.character()?;
            let tail = if self.gates().event_tail() {
                Some(self.event_tail()?)
            } else {
                None
            };
            events.push(MapEvent { character, tail });
        }
        let raw_1eb0 = self.raw("+0x1eb0 … +0x1ed8", 11 * 4)?;
        let raw_1e98 = self.capture("+0x1e98 vector", false, Self::skip_vec32)?;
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

    /// What follows a map event in the later builds: a flag, and with it a
    /// string of `u16 n` bytes.
    pub(super) fn event_tail(&mut self) -> Result<EventTail, StateError> {
        let flag = self.u8()?;
        let name = if flag != 0 {
            self.text16()?
        } else {
            RawText::default()
        };
        Ok(EventTail { flag, name })
    }

    /// A character object: a map event, the hero or a follower.
    pub(super) fn character(&mut self) -> Result<Character, StateError> {
        let gates = self.gates();
        let id = self.i32()?;
        let half_tile = (self.i32()?, self.i32()?);
        let raw_c0_ba = self.raw(names::C0_BA, 4 + 1)?;
        let raw_getters = self.raw(names::GETTERS, gates.getters_len())?;
        let raw_44 = self.raw(names::TILE, 4)?;
        let graphic = self.text16()?;
        let raw_48_4a = self.raw(names::OPACITY, 4)?;
        let direction = self.i16()?;
        let raw_4e_56_57 = self.raw(names::PATTERN, 2 + 2)?;
        let route_7c = self.capture(names::ROUTE_7C, false, Self::move_route)?;
        let route_90 = self.capture(names::ROUTE_90, false, Self::move_route)?;
        let raw_counters = self.raw(names::COUNTERS, 8 + 4 + 3)?;
        let raw_c4 = self.capture(names::VECTOR_C4, false, Self::skip_vec32)?;
        let raw_a8_words = self.raw(names::A8_WORDS, gates.a8_words_len())?;
        // The per-character string table: `i16 n` of (key, string), the keys from `0x93`.
        let keyed = gates.string_keys();
        let strings_08 = self.capture(names::STRINGS_08, true, |r| {
            for _ in 0..r.i16()?.max(0) {
                if keyed {
                    r.skip(4)?;
                }
                r.skip_text16()?;
            }
            Ok(())
        })?;
        let raw_144_50 = self.raw(names::W144_50, gates.w144_50_len())?;
        // Four integer maps of (key, value), from `0x93`.
        let maps_1a4 = if gates.int_maps() {
            self.capture(names::MAPS_1A4, false, |r| {
                if r.i32()? != CHARACTER_INT_MAPS {
                    return Err(StateError::Malformed);
                }
                for _ in 0..4 {
                    r.skip_records(8)?;
                }
                Ok(())
            })?
        } else {
            self.raw(names::MAPS_1A4, 0)?
        };
        let raw_78 = self.raw(names::W78, gates.raw_78_len())?;
        // The kind, from `0x96`: 1 adds six words (the owning event's page and
        // interpreter position).
        let kind = if gates.kind() { self.i32()? } else { 0 };
        let raw_interpreter = self.raw(names::INTERPRETER, if kind == 1 { 6 * 4 } else { 0 })?;
        let raw_11c = self.raw(names::W11C, gates.raw_11c_len())?;
        let raw_flag_d8 = if gates.flag_d8() {
            self.capture(names::FLAG_D8, false, |r| {
                if r.u8()? != 0 {
                    r.skip_words(8)?;
                }
                Ok(())
            })?
        } else {
            self.raw(names::FLAG_D8, 0)?
        };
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
            strings_08,
            raw_144_50,
            maps_1a4,
            raw_78,
            kind,
            raw_interpreter,
            raw_11c,
            raw_flag_d8,
        })
    }

    /// A move route: six flags, then commands of an id, an
    /// argument count, the arguments and a short string.
    pub(super) fn move_route(&mut self) -> Result<(), StateError> {
        self.skip(6)?;
        for _ in 0..self.count()? {
            self.skip(1)?;
            let args = usize::from(self.u8()?);
            self.skip_words(args)?;
            let len = usize::from(self.u8()?);
            self.skip(len)?;
        }
        Ok(())
    }
}
