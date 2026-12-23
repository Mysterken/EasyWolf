//! The engine's own snapshot format (`SaveData`): its magic, writer and reader.

use super::*;
use crate::actor::RouteTarget;
use crate::picture::PictureAttachments;
use crate::screen_mask::SavedMask;
use wolf_parsers::{MovementRoute, RouteCommand};

/// The first bytes of an engine save that holds a background sound, then its format version.
/// Version 3 adds the background sounds playing after the followers' places; a save with none
/// is still written as version 2, which older builds read.
pub(super) const MAGIC: &[u8; 8] = b"EWSAVE\0\x03";

/// Version 4 adds the random generator's state after the background sounds, which it always
/// holds, even when there are none. A save with no state is written as version 2 or 3.
pub(super) const MAGIC_V4: &[u8; 8] = b"EWSAVE\0\x04";

/// Version 5 adds the hero's forced route, last. It says whether a generator's state comes
/// before it. A save on no route is written as an earlier version.
pub(super) const MAGIC_V5: &[u8; 8] = b"EWSAVE\0\x05";

/// Version 2 of the engine's save, which holds the hero's half tile and the followers' places
/// but no background sound: a load reads it with none playing.
pub(super) const MAGIC_V2: &[u8; 8] = b"EWSAVE\0\x02";

/// Version 1 of the engine's save, which holds neither: a load reads it as before.
pub(super) const MAGIC_V1: &[u8; 8] = b"EWSAVE\0\x01";

/// Whether `bytes` open an engine snapshot of any version.
pub(super) fn is_snapshot(bytes: &[u8]) -> bool {
    [MAGIC_V5, MAGIC_V4, MAGIC, MAGIC_V2, MAGIC_V1]
        .iter()
        .any(|magic| bytes.starts_with(magic.as_slice()))
}

/// The cipher keys of the engine's saves, "EWS".
pub(super) const ENGINE_KEYS: [u8; 3] = *b"EWS";

impl SaveData {
    /// String variable `var` (`S[n]`, or system string `n`).
    pub fn string(&self, var: i32) -> String {
        match VarRef::decode(var) {
            VarRef::String(n) => self.variables.string(n).to_owned(),
            VarRef::SystemString(n) => self.variables.system_string(n).to_owned(),
            _ => String::new(),
        }
    }

    /// The save as bytes: the snapshot (`MAGIC`, then little-endian
    /// fields, maps in key order) inside Game.exe's v2 container
    /// ([`NativeSaveCipher::encrypt_v2`]), with the same keys every time.
    pub fn to_bytes(&self) -> Vec<u8> {
        NativeSaveCipher::encrypt_v2(&self.snapshot(), ENGINE_KEYS)
    }

    /// The snapshot [`Self::to_bytes`] encrypts.
    pub(super) fn snapshot(&self) -> Vec<u8> {
        let magic = match self.random_state {
            _ if self.hero_route.is_some() => MAGIC_V5,
            Some(_) => MAGIC_V4,
            None if self.bgs.is_empty() => MAGIC_V2,
            None => MAGIC,
        };
        let mut out = Writer(magic.to_vec());
        let vars = &self.variables;
        out.ints(&vars.globals);
        out.strings(&vars.strings);
        out.ints(&vars.system);
        out.strings(&vars.system_strings);
        let mut selves: Vec<_> = vars.self_vars.iter().collect();
        selves.sort_unstable_by_key(|&(&key, _)| key);
        out.count(selves.len());
        for (&(map, event), values) in selves {
            out.u32(map);
            out.u32(event);
            values.iter().for_each(|&value| out.i32(value));
        }
        let mut commons: Vec<_> = self.common_selves.iter().collect();
        commons.sort_unstable_by_key(|&(id, _)| id);
        out.count(commons.len());
        for (id, cself) in commons {
            out.u32(id);
            for n in 0..COMMON_SELF_COUNT {
                if COMMON_SELF_STRINGS.contains(&n) {
                    out.string(cself.string(n));
                } else {
                    out.i32(cself.int(n));
                }
            }
        }
        (0..PARTY_SLOTS).for_each(|slot| out.string(self.party.sprite(slot)));
        out.u32(self.map_id);
        out.i32(self.position.0);
        out.i32(self.position.1);
        out.0.push(self.direction);
        out.i32(self.bgm_number.unwrap_or(-1));
        out.0.push(u8::from(self.bgm_number.is_some()));
        out.string(&self.bgm_file);
        match self.hero_half_tile {
            Some(at) => {
                out.0.push(1);
                out.i32(at.x);
                out.i32(at.y);
            }
            None => out.0.push(0),
        }
        out.count(self.followers.len());
        for follower in &self.followers {
            out.i32(follower.position.x);
            out.i32(follower.position.y);
            out.0.push(follower.direction);
        }
        if magic == MAGIC_V2 {
            return out.0;
        }
        out.count(self.bgs.len());
        for (&channel, bgs) in &self.bgs {
            out.i32(channel);
            out.string(&bgs.file);
            out.i32(bgs.volume);
            out.i32(bgs.pitch);
            out.i32(bgs.pan);
            out.i32(bgs.number.unwrap_or(-1));
        }
        if magic == MAGIC_V5 {
            out.0.push(u8::from(self.random_state.is_some()));
        }
        if let Some(state) = self.random_state {
            out.u32(state);
        }
        if let Some(saved) = &self.hero_route {
            out.route(saved);
        }
        out.0
    }

    /// The save `bytes` hold: an unencrypted snapshot, a v2 or v3 container
    /// holding one, or a Game.exe save, of which the variables are kept.
    /// `None` for anything else, or a save cut short. The strings of a
    /// Game.exe save are read as `encoding`, the game's text encoding.
    pub fn from_bytes(bytes: &[u8], encoding: WolfEncoding) -> Option<Self> {
        if is_snapshot(bytes) {
            return Self::from_snapshot(bytes);
        }
        // Flag 0x55 with mode 0 (v3.05 to v3.303) is still the v2 cipher.
        let payload = if bytes.get(6) == Some(&V3_FLAG) && bytes.get(8) != Some(&0) {
            NativeSaveCipher::decrypt_v3_payload(bytes).ok()?
        } else {
            NativeSaveCipher::decrypt_v2_payload(bytes).ok()?
        };
        if is_snapshot(&payload) {
            return Self::from_snapshot(&payload);
        }
        if payload.first() != Some(&RECORD_DELIMITER) {
            return None;
        }
        let native = NativeSave::parse(bytes).ok()?.with_encoding(encoding);
        let (variables, common_selves) = native.parse_variables().ok()?;
        let mut data = Self {
            random_state: native.random_state(),
            variables,
            common_selves,
            ..Self::default()
        };
        let native = Rc::new(native);
        // A build whose state layout is not decoded keeps its variables only.
        // The v2 game's state decodes, but its tail does not.
        if let Ok(state) = native.native_state() {
            data.native_base = NativeBase(Some(Rc::clone(&native)));
            data.apply_state(&state);
            data.screen_tone = native.screen_tone();
            data.map_zoom = native.map_zoom();
            // Only a save of a map (`System.sav`'s is -1) holds a game.
            if state.map.id >= 0
                && let Ok(tail) = native.native_tail()
            {
                data.apply_tail(&tail);
                data.mask = saved_mask(&state, &tail);
            }
        }
        Some(data)
    }

    /// Takes the map, the hero, the party and the map events from a decoded
    /// Game.exe state. The stream holds half tiles (a tile is two of them,
    /// the hero's start on the Sample Game's map 1 is half tile (30, 42) for
    /// tile (15, 21)), so the hero's tile is half of its half tile. A state
    /// without a map (id below 0) changes nothing. The play time is system
    /// variable 29, left as the store has it when the layout's
    /// stream is not read that far. The tiles are the stream's. The camera, the music and
    /// everything else the stream holds are not restored.
    pub(super) fn apply_state(&mut self, state: &NativeState) {
        let Ok(map_id) = u32::try_from(state.map.id) else {
            return;
        };
        self.map_id = map_id;
        self.camera = Some(state.map.camera);
        self.bgm_file.clone_from(&state.bgm);
        self.bgm_levels = Some(BgmLevels {
            volume: state.bgm_volume,
            pitch: state.bgm_pitch,
            pan: state.bgm_pan,
        });
        self.bgs.clone_from(&state.bgs);
        if let Some(seconds) = state.play_seconds {
            self.variables
                .system
                .insert(SYSTEM_PLAY_TIME, seconds.max(0));
        }
        self.tiles.clone_from(&state.tiles);
        self.position = (
            state.hero.half_tile.0.div_euclid(2),
            state.hero.half_tile.1.div_euclid(2),
        );
        self.direction = numpad(state.hero.direction);
        self.hero_opacity = Some(state.hero.opacity);
        self.hero_move_speed = Some(state.hero.move_speed);
        self.hero_route = state.hero.forced_route.clone().map(Box::new);
        self.hero_height = Some(state.hero.height);
        self.hero_half_tile = Some(HalfPoint {
            x: state.hero.half_tile.0,
            y: state.hero.half_tile.1,
        });
        self.followers = state
            .followers
            .iter()
            .map(|follower| FollowerPlace {
                position: HalfPoint {
                    x: follower.half_tile.0,
                    y: follower.half_tile.1,
                },
                direction: numpad(follower.direction),
            })
            .collect();
        let mut sprites: [String; PARTY_SLOTS] = Default::default();
        let members = std::iter::once(&state.hero).chain(&state.followers);
        for (sprite, member) in sprites.iter_mut().zip(members) {
            sprite.clone_from(&member.graphic);
        }
        self.party = Party::from_sprites(sprites);
        self.events = state
            .map
            .events
            .iter()
            .map(|event| SavedEvent {
                id: event.id,
                position: event.half_tile,
                graphic: event.graphic.clone(),
                direction: numpad(event.direction),
                erased: event.erased && event.kind != 1,
                live: None,
                route_index: Some(usize::try_from(event.route_index).unwrap_or(0)),
                move_speed: Some(event.move_speed),
                height: event.height,
                tile: Some(event.tile),
                // An event saved as running is set up again on load.
                forced_route: event.forced_route.clone().filter(|_| event.kind != 1),
            })
            .collect();
        let mut attachments = PictureAttachments::default();
        attachments.restore(RouteTarget::Hero, &state.hero.attachments);
        for (slot, follower) in state.followers.iter().enumerate() {
            attachments.restore(RouteTarget::Follower(slot), &follower.attachments);
        }
        for event in &state.map.events {
            if let Ok(id) = u32::try_from(event.id) {
                attachments.restore(RouteTarget::Event(id), &event.attachments);
            }
        }
        self.attachments = attachments;
    }

    /// Takes the changeable database and the pictures from a decoded tail.
    pub(super) fn apply_tail(&mut self, tail: &NativeTail) {
        // A tail without database records leaves the engine's own values.
        self.cdb = (!tail.cdb.is_empty()).then(|| tail.cdb.clone());
        self.pictures = Some(tail.pictures.iter().map(NativePicture::restored).collect());
    }

    pub(super) fn from_snapshot(bytes: &[u8]) -> Option<Self> {
        // Version 1 stops after the music, version 2 after the followers, version 3 holds the
        // background sounds too, version 4 the generator's state after them, version 5 the
        // hero's forced route.
        let version = [MAGIC_V1, MAGIC_V2, MAGIC, MAGIC_V4, MAGIC_V5]
            .iter()
            .zip(1_u8..)
            .find_map(|(magic, version)| bytes.starts_with(magic.as_slice()).then_some(version))?;
        let current = version >= 2;
        let mut input = Reader(bytes.get(MAGIC.len()..)?);
        let mut variables = VariableStore::new();
        variables.globals = input.ints()?;
        variables.strings = input.strings()?;
        variables.system = input.ints()?;
        variables.system_strings = input.strings()?;
        for _ in 0..input.u32()? {
            let key = (input.u32()?, input.u32()?);
            let mut values = [0; SELF_VARIABLE_COUNT];
            for value in &mut values {
                *value = input.i32()?;
            }
            variables.self_vars.insert(key, values);
        }
        let mut common_selves = CommonSelves::default();
        for _ in 0..input.u32()? {
            let cself = common_selves.get_mut(input.u32()?);
            for n in 0..COMMON_SELF_COUNT {
                if COMMON_SELF_STRINGS.contains(&n) {
                    cself.set_string(n, &input.string()?);
                } else {
                    cself.set_int(n, input.i32()?);
                }
            }
        }
        let mut sprites: [String; PARTY_SLOTS] = Default::default();
        for sprite in &mut sprites {
            *sprite = input.string()?;
        }
        let map_id = input.u32()?;
        let position = (input.i32()?, input.i32()?);
        let direction = input.u8()?;
        let number = input.i32()?;
        let bgm_number = (input.u8()? != 0).then_some(number);
        let bgm_file = input.string()?;
        let (hero_half_tile, followers) = if current {
            input.hero_and_followers()?
        } else {
            (None, Vec::new())
        };
        let bgs = if version >= 3 {
            input.background_sounds()?
        } else {
            BTreeMap::new()
        };
        let (random_state, hero_route) = input.random_state_and_route(version)?;
        input.0.is_empty().then_some(Self {
            random_state,
            variables,
            common_selves,
            party: Party::from_sprites(sprites),
            map_id,
            position,
            direction,
            bgm_number,
            bgm_file,
            bgm_levels: None,
            // An engine snapshot holds no mask.
            mask: None,
            bgs,
            events: Vec::new(),
            cdb: None,
            pictures: None,
            camera: None,
            screen_tone: None,
            map_zoom: None,
            tiles: None,
            tileset: None,
            event_pages: MapEventPages::default(),
            native_base: NativeBase::default(),
            bank_capacities: None,
            hero_opacity: None,
            hero_move_speed: None,
            hero_route,
            hero_height: None,
            attachments: PictureAttachments::default(),
            hero_half_tile,
            followers,
        })
    }
}

pub(super) struct Writer(pub(super) Vec<u8>);

impl Writer {
    pub(super) fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn i32(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    /// A forced route: the route's record bytes and flags, the next command's index, then each
    /// command's id and arguments.
    fn route(&mut self, saved: &SavedRoute) {
        self.0.extend_from_slice(&saved.route.unknown);
        self.0.push(saved.route.flags);
        self.count(saved.index);
        self.count(saved.route.commands.len());
        for command in &saved.route.commands {
            self.0.push(command.id);
            self.count(command.args.len());
            command.args.iter().for_each(|&arg| self.i32(arg));
        }
    }

    pub(super) fn count(&mut self, n: usize) {
        self.u32(u32::try_from(n).unwrap_or(u32::MAX));
    }

    pub(super) fn string(&mut self, text: &str) {
        self.count(text.len());
        self.0.extend_from_slice(text.as_bytes());
    }

    pub(super) fn ints(&mut self, map: &VarTable<i32>) {
        let mut entries: Vec<_> = map.iter().collect();
        entries.sort_unstable();
        self.count(entries.len());
        for (key, &value) in entries {
            self.u32(key);
            self.i32(value);
        }
    }

    pub(super) fn strings(&mut self, map: &VarTable<String>) {
        let mut entries: Vec<_> = map.iter().collect();
        entries.sort_unstable();
        self.count(entries.len());
        for (key, value) in entries {
            self.u32(key);
            self.string(value);
        }
    }
}

pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl Reader<'_> {
    /// The hero's half tile (a flag, then the tile) and the followers' places (a count, then
    /// each one's half tile and facing), as a version 2 snapshot holds them.
    pub(super) fn hero_and_followers(&mut self) -> Option<(Option<HalfPoint>, Vec<FollowerPlace>)> {
        let mut hero_half_tile = None;
        if self.u8()? != 0 {
            hero_half_tile = Some(HalfPoint {
                x: self.i32()?,
                y: self.i32()?,
            });
        }
        let mut followers = Vec::new();
        for _ in 0..self.u32()? {
            followers.push(FollowerPlace {
                position: HalfPoint {
                    x: self.i32()?,
                    y: self.i32()?,
                },
                direction: self.u8()?,
            });
        }
        Some((hero_half_tile, followers))
    }

    /// The background sounds of a version 3 snapshot: a count, then per channel its number, file,
    /// volume, pitch, pan and list row (-1 for none).
    pub(super) fn background_sounds(&mut self) -> Option<BTreeMap<i32, SavedBgs>> {
        let mut bgs = BTreeMap::new();
        for _ in 0..self.u32()? {
            let channel = self.i32()?;
            let file = self.string()?;
            let (volume, pitch, pan) = (self.i32()?, self.i32()?, self.i32()?);
            let number = self.i32()?;
            bgs.insert(
                channel,
                SavedBgs {
                    file,
                    volume,
                    pitch,
                    pan,
                    number: (number >= 0).then_some(number),
                },
            );
        }
        Some(bgs)
    }

    pub(super) fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    /// What follows the background sounds: from version 4 the generator's state (a flag says so
    /// from version 5), then the hero's forced route from version 5.
    fn random_state_and_route(
        &mut self,
        version: u8,
    ) -> Option<(Option<u32>, Option<Box<SavedRoute>>)> {
        let has_random_state = match version {
            4 => true,
            5 => self.u8()? != 0,
            _ => false,
        };
        let random_state = if has_random_state {
            Some(self.u32()?)
        } else {
            None
        };
        let route = if version >= 5 {
            Some(Box::new(self.route()?))
        } else {
            None
        };
        Some((random_state, route))
    }

    /// A forced route as [`Writer::route`] wrote it.
    fn route(&mut self) -> Option<SavedRoute> {
        let mut unknown = [0; 5];
        for byte in &mut unknown {
            *byte = self.u8()?;
        }
        let flags = self.u8()?;
        let index = usize::try_from(self.u32()?).ok()?;
        let mut commands = Vec::new();
        for _ in 0..self.u32()? {
            let id = self.u8()?;
            let mut args = Vec::new();
            for _ in 0..self.u32()? {
                args.push(self.i32()?);
            }
            commands.push(RouteCommand { id, args });
        }
        Some(SavedRoute {
            route: MovementRoute {
                unknown,
                flags,
                commands,
            },
            index,
        })
    }

    pub(super) fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    pub(super) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub(super) fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub(super) fn string(&mut self) -> Option<String> {
        let len = usize::try_from(self.u32()?).ok()?;
        String::from_utf8(self.take(len)?.to_vec()).ok()
    }

    pub(super) fn ints(&mut self) -> Option<VarTable<i32>> {
        (0..self.u32()?)
            .map(|_| Some((self.u32()?, self.i32()?)))
            .collect()
    }

    pub(super) fn strings(&mut self) -> Option<VarTable<String>> {
        (0..self.u32()?)
            .map(|_| Some((self.u32()?, self.string()?)))
            .collect()
    }
}

/// The screen mask a decoded save holds. The `0x7D` layout's records keep no mask flags, and
/// its mask was not confirmed.
fn saved_mask(state: &NativeState, tail: &NativeTail) -> Option<SavedMask> {
    if state.layout == StateLayout::Version200 {
        return None;
    }
    let characters = std::iter::once(&state.hero)
        .chain(&state.followers)
        .chain(&state.map.events)
        .filter(|character| character.masked)
        .map(|character| character.id)
        .collect();
    Some(SavedMask {
        records: tail.mask.clone(),
        pictures: tail
            .pictures
            .iter()
            .filter(|picture| picture.masked)
            .map(|picture| picture.id)
            .collect(),
        characters,
    })
}
