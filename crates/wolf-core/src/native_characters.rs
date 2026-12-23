//! The character of a map event, built from the event's pages.
//!
//! A save on a map the base does not hold has no character to patch for the
//! map's events, so each is built from the page the engine shows and the live
//! values the engine tracks (position, facing, sheet, options, speeds,
//! opacity). Every row not derived from the page is a constant of the event
//! at rest, or is taken from the base and reported when it is a guess
//! ([`BuildNotes`]).

use std::sync::Arc;

use wolf_parsers::RouteCommand;
use wolf_parsers::map::{WolfEventPage, WolfMapEvent};
use wolf_parsers::text::WolfEncoding;

use crate::command_list::CommandList;
use crate::native_stream::{Character, Gates, ROUTE_INDEX_AT, Raw, RawText, names};
use crate::save::{SavedEvent, StateLayout};

/// The route header of a character no forced route has overwritten.
const IDLE_ROUTE_HEADER: [u8; 6] = [3, 3, 3, 0, 3, 2];

/// The value both virtual getters give for a map event.
const EVENT_GETTER: i32 = -1;

/// Move type 1: the custom route, the only page whose is not 0.
const MOVE_CUSTOM: u8 = 1;

/// The guess for a custom route the base does not hold (E3: 1 for
/// the two events with one command, 2 for the one with five).
const CUSTOM_ROUTE_GUESS: i16 = 1;

/// What of one page of a map event a character holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRecord {
    /// The tileset tile drawn, `-1` for a character sheet or nothing.
    pub tile_id: i32,
    /// Opacity, `0..=255`.
    pub opacity: u8,
    /// The page's render mode byte, as stored.
    pub render_mode: u8,
    /// The page's initial facing, numpad notation.
    pub direction: u8,
    /// The sheet column (pattern) drawn at rest.
    pub frame: u8,
    /// Animation frequency, move speed, move frequency.
    pub settings: [u8; 3],
    /// Move type: 1 is a custom route.
    pub move_type: u8,
    /// The page's option bits.
    pub flags: u8,
    /// The route's option flags, as stored.
    pub route_flags: u8,
    /// The shadow graphic number.
    pub shadow_graphic: u8,
    /// The page's custom movement route.
    pub route: Vec<RouteCommand>,
    /// The page's commands, for a command 210 that calls the map event.
    pub commands: Arc<CommandList>,
    /// The page's start conditions, for a command 210 that calls the page in force.
    pub conditions: PageConditions,
}

/// The four start conditions of a page, as stored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PageConditions {
    /// Operator bytes: low nibble non-zero when in use, high nibble the comparison.
    pub operators: [u8; 4],
    /// The variable each condition tests.
    pub variables: [i32; 4],
    /// The value each condition compares with.
    pub values: [i32; 4],
}

impl From<&WolfEventPage> for PageRecord {
    fn from(page: &WolfEventPage) -> Self {
        Self {
            tile_id: page.graphic_tile_id,
            opacity: page.opacity,
            render_mode: page.render_mode,
            direction: page.direction,
            frame: page.frame,
            settings: page.movement_settings,
            move_type: page.move_type,
            flags: page.flags,
            route_flags: page.route_flags,
            shadow_graphic: page.shadow_graphic,
            route: page.route.clone(),
            commands: Arc::new(CommandList::from(page.commands.clone())),
            conditions: PageConditions {
                operators: page.condition_operators,
                variables: page.condition_variables,
                values: page.condition_values,
            },
        }
    }
}

/// The pages of one map event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRecord {
    /// The event's ID.
    pub id: u32,
    /// The event's name in the map file, which the event tail repeats.
    pub name: String,
    /// The event's pages, in page order.
    pub pages: Vec<PageRecord>,
}

/// The pages of every event of the map shown, in map order; shared, so that
/// the snapshot of a running game does not copy them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MapEventPages(pub Arc<Vec<EventRecord>>);

impl MapEventPages {
    /// Builds the page records of every event in `events`, in map order.
    pub fn of_events(events: &[WolfMapEvent]) -> Self {
        Self(Arc::new(
            events
                .iter()
                .map(|event| EventRecord {
                    id: event.id,
                    name: event.name.as_str().to_owned(),
                    pages: event.pages.iter().map(PageRecord::from).collect(),
                })
                .collect(),
        ))
    }

    /// Returns the record of the event with this `id`, if the map has one.
    pub fn event(&self, id: u32) -> Option<&EventRecord> {
        self.0.iter().find(|event| event.id == id)
    }
}

/// The values of a map event the engine tracks, which a command may change
/// from the page's: they replace the page's in the character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveEvent {
    /// The page shown, `None` when no page's conditions hold.
    pub page: Option<usize>,
    /// Option bits ([`wolf_parsers::map::page_options`]).
    pub options: u8,
    /// Animation frequency.
    pub animation_frequency: u8,
    /// Move speed.
    pub move_speed: u8,
    /// Move frequency.
    pub move_frequency: u8,
    /// Opacity, `0..=255`.
    pub opacity: u8,
    /// The sheet column drawn at rest.
    pub pattern: u8,
    /// Height off the ground.
    pub height: i32,
    /// Erased by command 173.
    pub erased: bool,
    /// The page route's instruction pointer; `None` when the engine does not track it.
    pub route_index: Option<usize>,
}

impl LiveEvent {
    /// An event that shows `page` as it starts: nothing changed from the
    /// page's own values.
    pub fn of_page(index: Option<usize>, page: Option<&PageRecord>) -> Self {
        Self {
            page: index,
            options: page.map_or(0, |p| p.flags),
            animation_frequency: page.map_or(DEFAULT_SETTING, |p| p.settings[0]),
            move_speed: page.map_or(DEFAULT_SETTING, |p| p.settings[1]),
            move_frequency: page.map_or(DEFAULT_SETTING, |p| p.settings[2]),
            opacity: page.map_or(u8::MAX, |p| p.opacity),
            pattern: page.map_or(0, |p| p.frame),
            height: 0,
            erased: false,
            route_index: None,
        }
    }
}

/// An animation frequency, move speed or move frequency of 3: "Standard".
const DEFAULT_SETTING: u8 = 3;

/// What a character with no page shown holds where a page would give a
/// value, as the one such event of the Sample and v3 saves stores it (Sample
/// event 9, "Cook (Bakery)", whose only page needs `V[0] == 1`); the spec took
/// those for run-time overrides. They cover the option bits, the route flags,
/// four counters, two flags, the start direction and pattern, and the current
/// pattern.
mod no_page {
    pub const OPTIONS: u8 = 3;
    pub const ROUTE_FLAGS: u8 = 2;
    pub const COUNTERS: [i16; 4] = [0, 3, 6, 2];
    pub const A8_FLAGS: [u8; 2] = [1, 0];
    pub const START: i32 = (2 << 16) | 1;
    pub const PATTERN: i16 = 1;
    pub const MARK_57: u8 = 1;
}

/// What the builder had to assume, for the caller to report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildNotes {
    /// Events with no page shown: built as an empty character.
    pub without_page: Vec<i32>,
    /// Events with a custom route whose is a guess (E3).
    pub guessed_a4: Vec<i32>,
}

/// The context a character is built in. `base` of [`Self::map_event`] is the
/// character of the same event on the same map in the stream written over, if
/// there is one.
pub struct CharacterBuild<'a> {
    /// The state stream layout the character is written in.
    pub layout: StateLayout,
    /// The version magic of the stream the character is written into: before `0x93` its
    /// string table holds no keys.
    pub version_magic: u16,
    /// The encoding of the game's text.
    pub encoding: WolfEncoding,
    /// The base's hero, whose trailing flag block every character of a save
    /// shares (absent in the `0x9B` layout).
    pub flag_block: &'a Raw,
}

impl CharacterBuild<'_> {
    /// The character of map event `saved` of `record`: the page `live` picks,
    /// the engine's values over it.
    pub fn map_event(
        &self,
        record: &EventRecord,
        saved: &SavedEvent,
        live: &LiveEvent,
        base: Option<&Character>,
        notes: &mut BuildNotes,
    ) -> Character {
        let page = live.page.and_then(|index| record.pages.get(index));
        let extended = self.layout.has_extended_characters();
        // The `0x7D` record has none of the string table, the maps or the words the later builds
        // added: those runs stay empty, as in a stream read from a save.
        let v200 = self.layout == StateLayout::Version200;
        let text = |s: &str| RawText::from_text(s, self.encoding);
        let (move_type, route_flags, options, settings, opacity, pattern, start) =
            page_values(page, live, saved.id, notes);
        let a4 = a4(saved.id, move_type, live, base, notes);

        let mut c0_ba = Vec::new();
        c0_ba.extend(live.height.to_le_bytes());
        c0_ba.push(u8::from(live.erased));

        let mut getters = Vec::new();
        if extended {
            getters.extend(EVENT_GETTER.to_le_bytes());
            getters.extend(EVENT_GETTER.to_le_bytes());
        }

        let mut opacity_bytes = Vec::new();
        opacity_bytes.extend(i16::from(opacity).to_le_bytes());
        opacity_bytes.extend(i16::from(page.map_or(0, |p| p.render_mode)).to_le_bytes());

        let mut pattern_bytes = Vec::new();
        pattern_bytes.extend(pattern.to_le_bytes());
        // a `0x7D` page gives it the pass-through bit; a character with no page
        // keeps the mark of the later builds.
        let b51 = match (page.is_some(), v200) {
            (true, true) => (options >> 3) & 1,
            (true, false) => 0,
            (false, _) => no_page::MARK_57,
        };
        pattern_bytes.extend([0, b51]);

        let commands = page.map_or(&[][..], |p| &p.route);
        let route = route_bytes(settings, [move_type, options, route_flags], commands);

        let mut idle = IDLE_ROUTE_HEADER.to_vec();
        idle.extend(0i32.to_le_bytes());

        let shown = page.is_some();
        let counters = counter_bytes(shown, v200, move_type, settings, options, a4);
        let a8 = a8_bytes(shown, v200, options);

        let mut w144 = Vec::new();
        w144.extend(0i32.to_le_bytes());
        w144.push(0);
        w144.extend([0u8; 12]);
        w144.extend(start.to_le_bytes());

        let mut maps = Vec::new();
        maps.extend(4i32.to_le_bytes());
        maps.extend([0u8; 16]);

        // The per-character string table: one string, the sheet, under key
        // 0 while a page is shown.
        let gates = Gates {
            layout: self.layout,
            magic: self.version_magic,
        };
        let strings = string_table(page.map(|_| text(&saved.graphic)), gates.string_keys());

        Character {
            id: saved.id,
            half_tile: saved.position,
            raw_c0_ba: raw(names::C0_BA, c0_ba),
            raw_getters: raw(names::GETTERS, getters),
            raw_44: raw(
                names::TILE,
                saved
                    .tile
                    .unwrap_or_else(|| page.map_or(-1, |p| p.tile_id))
                    .to_le_bytes()
                    .to_vec(),
            ),
            graphic: text(&saved.graphic),
            raw_48_4a: raw(names::OPACITY, opacity_bytes),
            direction: i16::from(saved.direction),
            raw_4e_56_57: raw(names::PATTERN, pattern_bytes),
            route_7c: raw(names::ROUTE_7C, route),
            route_90: raw(names::ROUTE_90, idle),
            raw_counters: raw(names::COUNTERS, counters),
            raw_c4: raw(names::VECTOR_C4, vec![0; 4]),
            raw_a8_words: raw(names::A8_WORDS, a8),
            strings_08: Raw {
                name: names::STRINGS_08,
                bytes: if v200 { Vec::new() } else { strings },
                text: !v200,
            },
            raw_144_50: raw(names::W144_50, if v200 { Vec::new() } else { w144 }),
            maps_1a4: raw(names::MAPS_1A4, if v200 { Vec::new() } else { maps }),
            raw_78: raw(names::W78, if v200 { Vec::new() } else { vec![0; 4] }),
            kind: 0,
            raw_interpreter: raw(names::INTERPRETER, Vec::new()),
            raw_11c: raw(
                names::W11C,
                if v200 {
                    Vec::new()
                } else {
                    i32::from(page.map_or(0, |p| p.shadow_graphic))
                        .to_le_bytes()
                        .to_vec()
                },
            ),
            raw_flag_d8: if extended {
                self.flag_block.clone()
            } else {
                raw(names::FLAG_D8, Vec::new())
            },
        }
    }
}

/// The values a page gives, or the ones of a character with none (noted in `notes`):
/// move type, route flags, options, the three settings, opacity, pattern and the start
/// word (direction and frame).
fn page_values(
    page: Option<&PageRecord>,
    live: &LiveEvent,
    id: i32,
    notes: &mut BuildNotes,
) -> (u8, u8, u8, [u8; 3], u8, i16, i32) {
    match page {
        Some(p) => (
            p.move_type,
            p.route_flags,
            live.options,
            [
                live.animation_frequency,
                live.move_speed,
                live.move_frequency,
            ],
            live.opacity,
            i16::from(live.pattern),
            (i32::from(p.direction) << 16) | i32::from(p.frame),
        ),
        None => {
            notes.without_page.push(id);
            (
                0,
                no_page::ROUTE_FLAGS,
                no_page::OPTIONS,
                [DEFAULT_SETTING; 3],
                u8::MAX,
                no_page::PATTERN,
                no_page::START,
            )
        }
    }
}

/// The route block: the three settings, the move type, options and route flags,
/// then the commands (id, argument count, arguments, and the string argument's `01 00`).
fn route_bytes(settings: [u8; 3], kinds: [u8; 3], commands: &[RouteCommand]) -> Vec<u8> {
    let mut route = Vec::new();
    route.extend(settings);
    route.extend(kinds);
    route.extend(
        i32::try_from(commands.len())
            .unwrap_or(i32::MAX)
            .to_le_bytes(),
    );
    for command in commands {
        route.push(command.id);
        route.push(u8::try_from(command.args.len()).unwrap_or(u8::MAX));
        for arg in &command.args {
            route.extend(arg.to_le_bytes());
        }
        // The string argument of a route command: a NUL, as the map
        // file's terminator (`01 00`).
        route.extend([1, 0]);
    }
    route
}

/// The counters block: move type, speed, frequency and animation counters, and
/// the option bytes of the layout (`shown`: a page is shown).
fn counter_bytes(
    shown: bool,
    v200: bool,
    move_type: u8,
    settings: [u8; 3],
    options: u8,
    a4: i16,
) -> Vec<u8> {
    let [speed, frequency, animation] = if shown {
        [settings[1], settings[2], settings[0]].map(i16::from)
    } else {
        let [_, speed, frequency, animation] = no_page::COUNTERS;
        [speed, frequency, animation]
    };
    let mut counters = Vec::new();
    counters.extend(i16::from(move_type).to_le_bytes());
    counters.extend(speed.to_le_bytes());
    counters.extend(frequency.to_le_bytes());
    counters.extend(animation.to_le_bytes());
    counters.extend(a4.to_le_bytes());
    counters.extend([0; 2]);
    if v200 {
        //fixed direction (bit 2), above characters (bit 4), zero; the
        // pass-through bit went to its field.
        let fixed_direction = if shown { (options >> 2) & 1 } else { 0 };
        let above_characters = if shown { (options >> 4) & 1 } else { 0 };
        counters.extend([fixed_direction, above_characters, 0]);
    } else {
        // option bits 2 (fixed direction, seen in three
        // events), 3 and 4 (pass-through, above characters: no event of the
        // corpus has them).
        counters.extend((2..=4).map(|bit| (options >> bit) & 1));
    }
    counters
}

/// The words: the walk and idle animation flags, then the layout's zero words.
fn a8_bytes(shown: bool, v200: bool, options: u8) -> Vec<u8> {
    let flags = if v200 {
        //walk animation (bit 1), idle animation (bit 0).
        if shown {
            [(options >> 1) & 1, options & 1]
        } else {
            [1, 0]
        }
    } else if shown {
        [options & 1, (options >> 1) & 1]
    } else {
        no_page::A8_FLAGS
    };
    let mut a8 = flags.to_vec();
    if v200 {
        //… (16 zero bytes), (2)
        a8.extend([0u8; 16]);
        a8.extend(2i32.to_le_bytes());
    } else {
        // The record's next fields
        for word in [0i32, 0, 0, 0, 1, 0, 0, 0] {
            a8.extend(word.to_le_bytes());
        }
    }
    a8
}

/// The per-character string table: the sheet under key 0 while a page is shown, else
/// no string. The key is written only when `keyed` (from magic `0x93`).
fn string_table(sheet: Option<RawText>, keyed: bool) -> Vec<u8> {
    let mut strings = Vec::new();
    let Some(sheet) = sheet else {
        strings.extend(0i16.to_le_bytes());
        return strings;
    };
    strings.extend(1i16.to_le_bytes());
    if keyed {
        strings.extend(0u32.to_le_bytes());
    }
    strings.extend(
        u16::try_from(sheet.0.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    strings.extend(&sheet.0);
    strings
}

/// 0 unless the page moves along its custom route, then the pointer
/// the engine tracks, else the value of the base's character of the same
/// event, else a guess that is reported.
fn a4(
    id: i32,
    move_type: u8,
    live: &LiveEvent,
    base: Option<&Character>,
    notes: &mut BuildNotes,
) -> i16 {
    if move_type != MOVE_CUSTOM {
        return 0;
    }
    if let Some(index) = live.route_index {
        return i16::try_from(index).unwrap_or(i16::MAX);
    }
    let stored = base.and_then(|base| {
        let bytes = base.raw_counters.bytes.get(ROUTE_INDEX_AT..)?;
        Some(i16::from_le_bytes(*bytes.first_chunk()?))
    });
    stored.unwrap_or_else(|| {
        notes.guessed_a4.push(id);
        CUSTOM_ROUTE_GUESS
    })
}

fn raw(name: &'static str, bytes: Vec<u8>) -> Raw {
    Raw {
        name,
        bytes,
        text: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> PageRecord {
        PageRecord {
            tile_id: -1,
            opacity: 255,
            render_mode: 0,
            direction: 2,
            frame: 1,
            settings: [3, 4, 5],
            move_type: MOVE_CUSTOM,
            flags: 0x27,
            route_flags: 3,
            shadow_graphic: 1,
            route: vec![RouteCommand {
                id: 7,
                args: vec![-2, 9],
            }],
            commands: Arc::default(),
            conditions: Default::default(),
        }
    }

    fn saved() -> SavedEvent {
        SavedEvent {
            id: 4,
            position: (11, 13),
            graphic: "CharaChip/A.png".to_owned(),
            direction: 6,
            erased: false,
            live: None,
            route_index: None,
            move_speed: None,
            height: 0,
            tile: None,
            forced_route: None,
        }
    }

    fn build(layout: StateLayout, page: Option<PageRecord>) -> (Character, BuildNotes) {
        let record = EventRecord {
            id: 4,
            name: "Name".to_owned(),
            pages: page.into_iter().collect(),
        };
        let flag = raw(names::FLAG_D8, vec![1; 33]);
        let builder = CharacterBuild {
            layout,
            version_magic: layout.version_magic(),
            encoding: WolfEncoding::Utf8,
            flag_block: &flag,
        };
        let live = LiveEvent::of_page(Some(0), record.pages.first());
        let mut notes = BuildNotes::default();
        let character = builder.map_event(&record, &saved(), &live, None, &mut notes);
        (character, notes)
    }

    #[test]
    fn a_v200_character_keeps_to_the_shorter_record() {
        let (c, _) = build(StateLayout::Version200, Some(page()));
        //… (zeroes), (2).
        let tail = &c.raw_a8_words.bytes;
        assert_eq!(tail.len(), 2 + 16 + 4);
        assert_eq!(tail[2..18], [0; 16]);
        assert_eq!(tail[18..], 2i32.to_le_bytes());
        // What the later builds added is left empty.
        for raw in [
            &c.raw_getters,
            &c.strings_08,
            &c.raw_144_50,
            &c.maps_1a4,
            &c.raw_78,
            &c.raw_11c,
            &c.raw_flag_d8,
        ] {
            assert!(raw.bytes.is_empty(), "{}", raw.name);
        }
        assert_eq!(c.raw_counters.bytes.len(), 15);
    }

    #[test]
    fn a_v200_character_takes_its_option_bits_in_the_order_of_its_build() {
        // Options 0x27: bits 0, 1, 2 and 5; pass-through (3) and above characters (4) clear.
        let (c, _) = build(StateLayout::Version200, Some(page()));
        assert_eq!(c.raw_4e_56_57.bytes[3], 0);
        //walk animation (bit 1), idle animation (bit 0).
        assert_eq!(&c.raw_a8_words.bytes[..2], [1, 1]);
        // Fixed direction (bit 2), above characters (bit 4), then zero.
        assert_eq!(&c.raw_counters.bytes[12..], [1, 0, 0]);

        let mut passing = page();
        passing.flags = 0b1_0010;
        let (c, _) = build(StateLayout::Version200, Some(passing));
        assert_eq!(&c.raw_a8_words.bytes[..2], [1, 0]);
        assert_eq!(&c.raw_counters.bytes[12..], [0, 1, 0]);
        let mut passing = page();
        passing.flags = 0b0_1000;
        let (c, _) = build(StateLayout::Version200, Some(passing));
        assert_eq!(c.raw_4e_56_57.bytes[3], 1);

        // With no page: the mark, walk animation on, the rest clear.
        let (c, _) = build(StateLayout::Version200, None);
        assert_eq!(c.raw_4e_56_57.bytes[3], no_page::MARK_57);
        assert_eq!(&c.raw_a8_words.bytes[..2], [1, 0]);
        assert_eq!(&c.raw_counters.bytes[12..], [0, 0, 0]);
    }

    #[test]
    fn a_page_gives_its_rows_to_the_character() {
        let (c, notes) = build(StateLayout::Version224, Some(page()));
        assert_eq!((c.id, c.half_tile, c.direction), (4, (11, 13), 6));
        assert_eq!(c.raw_44.bytes, (-1i32).to_le_bytes());
        // Animation frequency, move speed, move frequency, move type, flags,
        // route flags, then one command: id, two arguments, the NUL string.
        assert_eq!(
            c.route_7c.bytes,
            [
                3, 4, 5, 1, 0x27, 3, 1, 0, 0, 0, 7, 2, 0xFE, 0xFF, 0xFF, 0xFF, 9, 0, 0, 0, 1, 0
            ]
        );
        // then (the guess), from
        // the option bits 2, 3, 4.
        assert_eq!(
            c.raw_counters.bytes,
            [1, 0, 4, 0, 5, 0, 3, 0, 1, 0, 0, 0, 1, 0, 0]
        );
        assert_eq!(notes.guessed_a4, [4]);
        //from the option bits 0 and 1.
        assert_eq!(&c.raw_a8_words.bytes[..2], [1, 1]);
        // direction in the high half, pattern in the low.
        assert_eq!(&c.raw_144_50.bytes[17..], (2i32 << 16 | 1).to_le_bytes());
        assert_eq!(c.raw_11c.bytes, 1i32.to_le_bytes());
        // The sheet under key 0 of the string table.
        assert_eq!(&c.strings_08.bytes[..8], [1, 0, 0, 0, 0, 0, 16, 0]);
        assert_eq!(c.raw_flag_d8.bytes, [1; 33]);
        assert_eq!(c.raw_getters.bytes.len(), 8);
    }

    #[test]
    fn the_v300_utf8_layout_has_no_getters_and_no_flag_block() {
        let (c, _) = build(StateLayout::Version300Utf8, Some(page()));
        assert!(c.raw_getters.bytes.is_empty());
        assert!(c.raw_flag_d8.bytes.is_empty());
    }

    #[test]
    fn a_character_with_no_page_is_the_one_cook_of_the_sample_saves() {
        let (c, notes) = build(StateLayout::Version224, None);
        assert_eq!(notes.without_page, [4]);
        assert_eq!(&c.route_7c.bytes[..6], [3, 3, 3, 0, 3, 2]);
        assert_eq!(c.raw_4e_56_57.bytes, [1, 0, 0, 1]);
        assert_eq!(c.strings_08.bytes, [0, 0]);
    }

    #[test]
    fn a4_follows_the_engine_then_the_base_for_a_custom_route_and_is_zero_otherwise() {
        let mut notes = BuildNotes::default();
        let unknown = LiveEvent::of_page(None, None);
        assert_eq!(a4(1, 0, &unknown, None, &mut notes), 0);
        let (mut base, _) = build(StateLayout::Version224, Some(page()));
        base.raw_counters.bytes[8..10].copy_from_slice(&2i16.to_le_bytes());
        assert_eq!(a4(1, MOVE_CUSTOM, &unknown, Some(&base), &mut notes), 2);
        assert!(notes.guessed_a4.is_empty());
        // The route pointer the engine tracks is written over the base's.
        let tracked = LiveEvent {
            route_index: Some(4),
            ..unknown
        };
        assert_eq!(a4(1, MOVE_CUSTOM, &tracked, Some(&base), &mut notes), 4);
        assert_eq!(a4(1, MOVE_CUSTOM, &tracked, None, &mut notes), 4);
        assert!(notes.guessed_a4.is_empty());
        // A page that does not run its own route holds none, whatever it was.
        assert_eq!(a4(1, 0, &tracked, None, &mut notes), 0);
        assert_eq!(
            a4(1, MOVE_CUSTOM, &unknown, None, &mut notes),
            CUSTOM_ROUTE_GUESS
        );
        assert_eq!(notes.guessed_a4, [1]);
    }
}
