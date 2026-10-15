//! What command 124 reads of the map and its characters: a snapshot the
//! [`crate::EventRunner`] takes before the events run (confirmed in Game.exe).

use crate::contact::HalfPoint;

/// Command 124 character fields, in the editor's order ("X Position
/// (Standard); Y Position (Standard); X Position (Precise); Y Position
/// (Precise); Height Off Ground (px); Direction (1-9); Screen X Position;
/// Screen Y Position; Shadow Sprite Number; Current Tile Tag Number; Event
/// ID (Even If Erased); On Screen?; Active Page; Run Type; Range Extension
/// X; Range Extension Y; Animation Pattern (0-9); Moving?"). Game.exe's
/// switch has 31 cases; 18..30 have no editor name.
pub mod character_field {
    pub const X: i32 = 0;
    pub const Y: i32 = 1;
    pub const PRECISE_X: i32 = 2;
    pub const PRECISE_Y: i32 = 3;
    pub const HEIGHT: i32 = 4;
    pub const DIRECTION: i32 = 5;
    pub const SCREEN_X: i32 = 6;
    pub const SCREEN_Y: i32 = 7;
    pub const SHADOW: i32 = 8;
    pub const TILE_TAG: i32 = 9;
    pub const EVENT_ID: i32 = 10;
    pub const ON_SCREEN: i32 = 11;
    pub const ACTIVE_PAGE: i32 = 12;
    pub const RUN_TYPE: i32 = 13;
    pub const RANGE_X: i32 = 14;
    pub const RANGE_Y: i32 = 15;
    pub const ANIMATION_PATTERN: i32 = 16;
    pub const MOVING: i32 = 17;
    /// The last case of; fields above it read 0.
    pub const LAST: i32 = 30;
}

/// The character IDs of command 124's character form.
pub mod character_id {
    /// The map event running the command (the interpreter's).
    pub const THIS_EVENT: i32 = -1;
    /// The hero.
    pub const HERO: i32 = -2;
    /// The followers, `-3` the first (- (id + 3) · 0x250`).
    pub const FOLLOWERS: core::ops::RangeInclusive<i32> = -7..=-3;
}

/// A map event's settings as command 124 reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventInfo {
    /// The event's number on the map.
    pub id: u32,
    /// The page shown, (`None` when no page's conditions hold).
    pub page: Option<usize>,
    /// The page's trigger.
    pub trigger: u8,
    /// The page's range extension (settings bytes 1 and 2).
    pub range: (u8, u8),
    /// Erased by command 173.
    pub erased: bool,
}

/// A character as command 124 reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CharacterInfo {
    /// Game.exe's position, in half tiles: the tile
    /// being stepped to during a step.
    pub position: HalfPoint,
    /// numpad 1..9.
    pub direction: u8,
    /// `None` for a party character (the hero, set).
    pub event: Option<EventInfo>,
}

/// The map and its characters, as command 124 reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MapInfo {
    /// The map shown.
    pub map_id: u32,
    /// Width and height in tiles.
    pub size: (i32, i32),
    pub hero: CharacterInfo,
    /// The map events, in map order.
    pub events: Vec<CharacterInfo>,
}

/// Who `id` names in command 124's character form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterLookup<'a> {
    Found(&'a CharacterInfo),
    /// No such character: the command reads -1.
    Missing,
    /// A follower, which the core does not keep on the map.
    Follower,
}

impl MapInfo {
    /// The character `id` names: `-1` the map event
    /// `this_event` (missing when the command runs outside a map event's
    /// scope), `-2` the hero, `-3..=-7` the followers, `0`
    /// and above a map event by ID (missing when the map has none).
    pub fn character(&self, id: i32, this_event: Option<u32>) -> CharacterLookup<'_> {
        let event_id = match id {
            character_id::HERO => return CharacterLookup::Found(&self.hero),
            character_id::THIS_EVENT => this_event,
            _ if character_id::FOLLOWERS.contains(&id) => return CharacterLookup::Follower,
            _ => u32::try_from(id).ok(),
        };
        event_id
            .and_then(|wanted| {
                self.events
                    .iter()
                    .find(|c| c.event.is_some_and(|e| e.id == wanted))
            })
            .map_or(CharacterLookup::Missing, CharacterLookup::Found)
    }

    /// Field `field` of `character` (Game.exe's switch):
    ///
    /// - `0` / `1`: `(position / 2 + width) % width` (the tile, wrapped by
    ///   the map's size), likewise Y;
    /// - `2` / `3`: `(position + 2·width) % (2·width)`;
    /// - `5`: the direction;
    /// - `10`: a map event's ID;
    /// - `12`: a map event's page + 1, 0 when none holds;
    /// - `13`: a map event's trigger, -1 when no page holds (adjusted
    ///   version 230 or more);
    /// - `14` / `15`: a map event's range extension, 0 when no page holds;
    /// - `12..=15` read 0 for the hero;
    /// - fields above 30 (and below 0) read 0.
    ///
    /// `None` (not answered) for the others, which need state the core does
    /// not keep (screen position, shadow, tile tags, the jump height,
    /// animation, movement flags), and for the hero's event ID.
    pub fn character_field(&self, character: &CharacterInfo, field: i32) -> Option<i32> {
        use character_field::{
            ACTIVE_PAGE, DIRECTION, EVENT_ID, LAST, PRECISE_X, PRECISE_Y, RANGE_X, RANGE_Y,
            RUN_TYPE, X, Y,
        };
        let (width, height) = self.size;
        let HalfPoint { x, y } = character.position;
        let event = character.event.as_ref();
        Some(match field {
            X => wrap(x / 2, width)?,
            Y => wrap(y / 2, height)?,
            PRECISE_X => wrap(x, width.wrapping_mul(2))?,
            PRECISE_Y => wrap(y, height.wrapping_mul(2))?,
            DIRECTION => i32::from(character.direction),
            EVENT_ID => i32::try_from(event?.id).unwrap_or(-1),
            // An erased event reads -1 (adjusted version 321 or more).
            ACTIVE_PAGE | RUN_TYPE if event.is_some_and(|e| e.erased) => -1,
            ACTIVE_PAGE => event.and_then(|e| e.page).map_or(0, page_number),
            RUN_TYPE => event.map_or(0, |e| e.page.map_or(-1, |_| i32::from(e.trigger))),
            RANGE_X => event
                .filter(|e| e.page.is_some())
                .map_or(0, |e| i32::from(e.range.0)),
            RANGE_Y => event
                .filter(|e| e.page.is_some())
                .map_or(0, |e| i32::from(e.range.1)),
            _ if !(0..=LAST).contains(&field) => 0,
            _ => return None,
        })
    }
}

/// `(value + size) % size` with Game.exe's 32-bit `idiv`; `None` for an
/// empty map.
fn wrap(value: i32, size: i32) -> Option<i32> {
    value.wrapping_add(size).checked_rem(size)
}

/// Page index `index` counted from 1.
fn page_number(index: usize) -> i32 {
    i32::try_from(index).map_or(i32::MAX, |i| i.saturating_add(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    fn event(id: u32, x: i32, y: i32, page: Option<usize>) -> CharacterInfo {
        CharacterInfo {
            position: HalfPoint { x, y },
            direction: 4,
            event: Some(EventInfo {
                id,
                page,
                trigger: 2,
                range: (1, 3),
                erased: false,
            }),
        }
    }

    fn map() -> MapInfo {
        MapInfo {
            map_id: 3,
            size: (20, 15),
            hero: CharacterInfo {
                position: HalfPoint::of_tile(7, 11),
                direction: 8,
                event: None,
            },
            events: vec![event(4, 10, 6, Some(1)), event(9, 3, 7, None)],
        }
    }

    fn found(lookup: CharacterLookup<'_>) -> &CharacterInfo {
        match lookup {
            CharacterLookup::Found(character) => character,
            other => panic!("expected a character, got {other:?}"),
        }
    }

    #[test]
    fn characters_resolve_like_game_exe() {
        let map = map();
        assert_eq!(found(map.character(-2, None)), &map.hero);
        assert_eq!(found(map.character(4, None)), &map.events[0]);
        assert_eq!(found(map.character(-1, Some(9))), &map.events[1]);
        for missing in [
            map.character(5, None),
            map.character(-1, None),
            map.character(-8, None),
        ] {
            assert_eq!(missing, CharacterLookup::Missing);
        }
        assert_eq!(map.character(-3, None), CharacterLookup::Follower);
        assert_eq!(map.character(-7, None), CharacterLookup::Follower);
    }

    #[test]
    fn fields_read_position_direction_and_page() {
        let map = map();
        let read = |c: &CharacterInfo, field| map.character_field(c, field);
        let hero = &map.hero;
        assert_eq!(
            [0, 1, 2, 3, 5].map(|f| read(hero, f)),
            [Some(7), Some(11), Some(14), Some(22), Some(8)]
        );
        // Half-tile positions truncate to the tile.
        let event = &map.events[1];
        assert_eq!(
            [0, 1, 2, 3, 5, 10].map(|f| read(event, f)),
            [Some(1), Some(3), Some(3), Some(7), Some(4), Some(9)]
        );
        // The page counts from 1; no page: 0, run type -1, no range.
        assert_eq!(
            [12, 13, 14, 15].map(|f| read(&map.events[0], f)),
            [Some(2), Some(2), Some(1), Some(3)]
        );
        assert_eq!(
            [12, 13, 14, 15].map(|f| read(event, f)),
            [Some(0), Some(-1), Some(0), Some(0)]
        );
        // The hero is a party character: no page fields, no event ID read.
        assert_eq!(
            [12, 13, 14, 15, 10].map(|f| read(hero, f)),
            [Some(0), Some(0), Some(0), Some(0), None]
        );
        // Beyond the switch: 0; unconfirmed state: not answered.
        assert_eq!(
            [31, -1, 4, 6, 17].map(|f| read(hero, f)),
            [Some(0), Some(0), None, None, None]
        );
    }

    #[test]
    fn positions_wrap_by_the_map_size() {
        let mut map = map();
        map.hero.position = HalfPoint { x: -2, y: 31 };
        let hero = map.hero;
        assert_eq!(
            [0, 1, 2, 3].map(|f| map.character_field(&hero, f)),
            [Some(19), Some(0), Some(38), Some(1)]
        );
        map.size = (0, 0);
        assert_eq!(map.character_field(&hero, 0), None);
    }
}
