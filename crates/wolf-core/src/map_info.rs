//! What command 124 reads of the map and its characters: a snapshot the [`crate::EventRunner`]
//! takes before the events run (as in Game.exe).

use std::sync::Arc;

use wolf_parsers::tileset::{PAST_END_FLAGS, passability};

use crate::character_shadow::{CharacterShadows, shadow_info_value};
use crate::collision::{
    AUTOTILE_ID_BASE, MapCollision, NO_TILE, PassabilityFlags, UnitTiles, is_empty_tile,
    stack_fully_passable, stack_slots_or_slot_zero, tile_tag,
};
use crate::compat::CompatProfile;
use crate::contact::HalfPoint;
use crate::map_edit::{ChipOverwrite, TileGrid, autotile_slots};
use crate::motion_history::MotionHistory;
use crate::native_characters::{LiveEvent, MapEventPages};
use crate::save::MapTileset;
use crate::variables::EventScope;

/// Command 124 character fields, in the editor's order ("X Position (Standard); Y Position
/// (Standard); X Position (Precise); Y Position (Precise); Height Off Ground (px); Direction (1-9);
/// Screen X Position; Screen Y Position; Shadow Sprite Number; Current Tile Tag Number; Event ID
/// (Even If Erased); On Screen?; Active Page; Run Type; Range Extension X; Range Extension Y;
/// Animation Pattern (0-9); Moving?; Chip Columns; Chip Rows; Total Patterns"). There are 31 source
/// fields; 21..30 have no editor name.
pub mod character_field {
    /// X position (standard), in tiles.
    pub const X: i32 = 0;
    /// Y position (standard), in tiles.
    pub const Y: i32 = 1;
    /// X position (precise).
    pub const PRECISE_X: i32 = 2;
    /// Y position (precise).
    pub const PRECISE_Y: i32 = 3;
    /// Height off the ground, in pixels.
    pub const HEIGHT: i32 = 4;
    /// Direction, numpad notation (1 to 9).
    pub const DIRECTION: i32 = 5;
    /// Screen X position.
    pub const SCREEN_X: i32 = 6;
    /// Screen Y position.
    pub const SCREEN_Y: i32 = 7;
    /// Shadow sprite number.
    pub const SHADOW: i32 = 8;
    /// Tile tag number of the tile under the character.
    pub const TILE_TAG: i32 = 9;
    /// Event ID, even if the event is erased.
    pub const EVENT_ID: i32 = 10;
    /// Whether the character is on screen.
    pub const ON_SCREEN: i32 = 11;
    /// Active page number.
    pub const ACTIVE_PAGE: i32 = 12;
    /// Run type.
    pub const RUN_TYPE: i32 = 13;
    /// Range extension X.
    pub const RANGE_X: i32 = 14;
    /// Range extension Y.
    pub const RANGE_Y: i32 = 15;
    /// Animation pattern.
    pub const ANIMATION_PATTERN: i32 = 16;
    /// Whether the character is moving.
    pub const MOVING: i32 = 17;
    /// Horizontal divisions of the character sheet.
    pub const CHIP_COLS: i32 = 18;
    /// Vertical divisions of the character sheet.
    pub const CHIP_ROWS: i32 = 19;
    /// "Total Patterns": the number of the sheet cell drawn.
    pub const TOTAL_PATTERNS: i32 = 20;
    /// Opacity, which the editor gives no name.
    pub const OPACITY: i32 = 26;
    /// Whether the direction is fixed (3.736).
    pub const DIRECTION_FIXED: i32 = 31;
    /// Whether the character is drawn above characters (3.736).
    pub const ABOVE_CHARACTERS: i32 = 32;
    /// The last field Game.exe has; fields above it read 0.
    pub const LAST: i32 = 32;
}

/// The character IDs of command 124's character form.
pub mod character_id {
    /// The map event running the command (the interpreter's).
    pub const THIS_EVENT: i32 = -1;
    /// The hero.
    pub const HERO: i32 = -2;
    /// The followers, `-3` the first.
    pub const FOLLOWERS: core::ops::RangeInclusive<i32> = -7..=-3;
    /// The first follower's ID; follower `k` is `FIRST_FOLLOWER - k`.
    pub const FIRST_FOLLOWER: i32 = -3;
}

/// Whether command 124 counts the effects on a character (flash, shake, opacity) in the
/// value it reads ([`MapInfo::character_field_with`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FieldEffects {
    /// A command without the option: the shake moves the screen position, nothing else
    /// counts.
    #[default]
    ScreenOnly,
    /// "Get the value without effect correction" unchecked: every effect counts.
    Included,
    /// The option checked: no effect counts.
    Excluded,
}

/// What a character is drawn from, as command 124 reads its chip fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawnSheet {
    /// No graphic.
    None,
    /// A base tile of the map.
    Chip,
    /// A character sheet.
    Sheet {
        /// Patterns in one direction's row.
        patterns: u8,
        /// The sheet holds the diagonals too, to the right of the four directions.
        eight_directions: bool,
    },
}

impl Default for DrawnSheet {
    /// The standard sheet of four directions and three patterns.
    fn default() -> Self {
        Self::Sheet {
            patterns: 3,
            eight_directions: false,
        }
    }
}

/// Rows of a character sheet.
const SHEET_ROWS: i32 = 4;

impl DrawnSheet {
    /// The columns and rows the graphic divides into, 0 and 0 with none.
    fn divisions(self) -> (i32, i32) {
        match self {
            Self::None => (0, 0),
            Self::Chip => (1, 1),
            Self::Sheet {
                patterns,
                eight_directions,
            } => {
                let sides = if eight_directions { 2 } else { 1 };
                (i32::from(patterns).saturating_mul(sides), SHEET_ROWS)
            }
        }
    }

    /// The number, from 1 and row by row, of the cell drawn for `direction` (numpad) and
    /// pattern `column`; 0 with no graphic.
    fn cell(self, direction: u8, column: i32) -> i32 {
        let Self::Sheet {
            eight_directions, ..
        } = self
        else {
            return self.divisions().0;
        };
        let columns = self.divisions().0;
        let diagonal_row = match direction {
            1 => Some(0),
            3 => Some(1),
            7 => Some(2),
            9 => Some(3),
            _ => None,
        };
        let (row, right) = match diagonal_row {
            Some(row) if eight_directions => (row, columns / 2),
            _ => (i32::from(direction).saturating_sub(2) / 2, 0),
        };
        row.saturating_mul(columns)
            .saturating_add(right)
            .saturating_add(column)
            .saturating_add(1)
    }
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
    /// Game.exe's drawn position, in quarter pixels
    /// on the map: the one that moves every tick during a step (the
    /// half-tile `position` jumps to the step's destination when it
    /// starts), less a map event's half-tile shift, plus the pixel-movement
    /// offset.
    pub quarter_pixel: (i32, i32),
    /// numpad 1..9.
    pub direction: u8,
    /// `None` for a party character (the hero, set).
    pub event: Option<EventInfo>,
    /// How far a jump or route command 58 lifts the drawn character, in
    /// pixels.
    pub lift: i32,
    /// The animation pattern drawn, `0..=2`: the left, middle or
    /// right step column of the sheet.
    pub pattern: i32,
    /// The character is walking between tiles (field 17).
    pub moving: bool,
    /// What the last movement phases did, which field 17 also reads.
    pub motion: MotionHistory,
    /// The move speed the character steps at: the hero's is what a save holds.
    pub move_speed: u8,
    /// The shadow sprite number: the active page's, -1 for none (255), 0
    /// for the hero and a map event with no page.
    pub shadow: i32,
    /// The tag number of the tiles at the character's feet, 0 for none.
    pub tile_tag: i32,
    /// A map event other characters cannot walk through: it shows a
    /// graphic, is not pass-through and is not erased.
    pub solid: bool,
    /// Pixels the shake effect draws the character away from its place.
    pub shake: (i32, i32),
    /// The opacity the character has, effects aside.
    pub opacity: u8,
    /// What the opacity effect adds to [`Self::opacity`].
    pub opacity_offset: i32,
    /// What the character is drawn from.
    pub sheet: DrawnSheet,
    /// "1x1 Hitbox": it takes the half row above its feet too.
    pub full_hitbox: bool,
    /// "Fixed Direction", as the page or a route command left it.
    pub direction_fixed: bool,
    /// "Above Characters", as the page or a route command left it.
    pub above_characters: bool,
}

/// Where a party follower stands, as a Game.exe save holds it: the half tile it
/// stands on (or steps to) and its facing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FollowerPlace {
    /// The position in half tiles.
    pub position: HalfPoint,
    /// The facing, numpad 1..9.
    pub direction: u8,
}
/// The map's tiles as command 124's map coordinate form reads them
/// Built once per map by the [`crate::EventRunner`]; the
/// per-cell answers come from the tileset's tags and passability.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MapGrid {
    /// Width and height in tiles.
    pub size: (i32, i32),
    /// Tile layers (`tiles` holds `size.0 * size.1` IDs for each).
    pub layers: usize,
    /// Raw tile IDs, layer by layer, row by row.
    pub tiles: Vec<u32>,
    /// Per cell: the tag number of the highest layer that has one, 0 for
    /// none.
    pub tags: Vec<u8>,
    /// The tag number of each layer's tile, layer by layer, row by row (like
    /// [`Self::tiles`]); 0 for none.
    pub layer_tags: Vec<u8>,
    /// Per cell: the tiles let a character in on all four edges.
    pub passable: Vec<bool>,
    /// The tileset's tag number of each tile slot ([`MapCollision::tile_slot`]),
    /// which an overwrite ([`Self::apply_overwrite`]) tags its new tiles from;
    /// empty for a grid with no tileset.
    pub tag_numbers: Arc<[u8]>,
    /// The tileset's chip files and passability flags, as a save holds them;
    /// `None` when the tileset lacks the 31 auto-tile files of the build.
    pub tileset: Option<MapTileset>,
    /// The tileset's [`wolf_parsers::WolfTileSet::past_end_passes`].
    pub past_end_passes: bool,
}

impl MapGrid {
    /// The tiles as the half-tile passability tests read them; `None` when
    /// the grid has no tileset ([`Self::tileset`]).
    pub fn unit_tiles(&self) -> Option<UnitTiles<'_>> {
        let tileset = self.tileset.as_ref()?;
        Some(UnitTiles {
            size: self.size,
            layers: self.layers,
            tiles: &self.tiles,
            flags: PassabilityFlags::Signed(&tileset.passability),
            past_end_passes: self.past_end_passes,
        })
    }

    /// Command 242 as Game.exe runs it, at once: fills the rectangle of
    /// `op`, reconnects the autotiles around it and refreshes the tags and
    /// passability of the cells it covers, so that a later read in the same
    /// tick sees them. The tags and passability follow the tileset the grid
    /// holds; a grid with no tileset keeps its passability.
    pub fn apply_overwrite(&mut self, op: &ChipOverwrite) {
        let (width, height) = self.size;
        let written = TileGrid {
            tiles: &mut self.tiles,
            width,
            height,
        }
        .overwrite(op);
        if !written || op.layer >= self.layers || op.width <= 0 || op.height <= 0 {
            return;
        }
        let right = op.x.saturating_add(op.width).min(width);
        let bottom = op.y.saturating_add(op.height).min(height);
        for y in op.y.max(0)..bottom {
            for x in op.x.max(0)..right {
                self.refresh_cell(op.layer, x, y);
            }
        }
    }

    /// Recomputes the tags and passability of `(x, y)` after its tile on
    /// `layer` changed; nothing happens off the map.
    fn refresh_cell(&mut self, layer: usize, x: i32, y: i32) -> Option<()> {
        let cell = self.cell(x, y)?;
        let cells = usize::try_from(self.size.0.checked_mul(self.size.1)?).ok()?;
        let at = |layer: usize| layer.checked_mul(cells)?.checked_add(cell);
        let raw = *self.tiles.get(at(layer)?)?;
        *self.layer_tags.get_mut(at(layer)?)? = tile_tag(&self.tag_numbers, raw);
        let tag = (0..self.layers)
            .rev()
            .filter_map(|layer| self.layer_tags.get(at(layer)?).copied())
            .find(|&tag| tag > 0)
            .unwrap_or(0);
        *self.tags.get_mut(cell)? = tag;
        if let Some(tileset) = &self.tileset {
            let slots = stack_slots_or_slot_zero((0..self.layers).rev().filter_map(|layer| {
                let raw = *self.tiles.get(at(layer)?)?;
                (!is_empty_tile(raw, layer)).then(|| MapCollision::tile_slot(raw))
            }));
            let flags = PassabilityFlags::Signed(&tileset.passability);
            let open = stack_fully_passable(slots, flags, self.past_end_passes);
            *self.passable.get_mut(cell)? = open;
        }
        Some(())
    }

    /// Index of `(x, y)` within one layer, `None` off the map.
    fn cell(&self, x: i32, y: i32) -> Option<usize> {
        let (width, height) = self.size;
        if !(0..width).contains(&x) || !(0..height).contains(&y) {
            return None;
        }
        usize::try_from(y.checked_mul(width)?.checked_add(x)?).ok()
    }

    /// Index of `(x, y)` on `layer` within the flat tile arrays, `None` off
    /// the map or the layers.
    fn layer_cell(&self, x: i32, y: i32, layer: usize) -> Option<usize> {
        if layer >= self.layers {
            return None;
        }
        let cells = usize::try_from(self.size.0.checked_mul(self.size.1)?).ok()?;
        layer.checked_mul(cells)?.checked_add(self.cell(x, y)?)
    }
}

/// The editor tile slot command 124 reads for a raw map tile word (command
/// 124's tile-slot helper): an autotile word is `word / 100000 - 1` (the blank autotile
/// 104444 is 0, 204444 is 1), a base tile `word` plus the autotile slot
/// count (16 in v2.x, 32 when `extended_autotiles`,
/// [`CompatProfile::extended_autotile_slots`]: tile 0 is 16 or 32, the slot
/// command 242 writes it from); [`NO_TILE`] is no tile, 0.
pub fn raw_tile_to_slot(raw: u32, extended_autotiles: bool) -> i32 {
    match raw {
        NO_TILE => 0,
        AUTOTILE_ID_BASE.. => i32::try_from(raw / AUTOTILE_ID_BASE)
            .unwrap_or(1)
            .saturating_sub(1),
        _ => i32::try_from(raw)
            .unwrap_or(0)
            .saturating_add(autotile_slots(extended_autotiles)),
    }
}

/// The map and its characters, as command 124 reads them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MapInfo {
    /// The map shown.
    pub map_id: u32,
    /// Width and height in tiles.
    pub size: (i32, i32),
    /// The hero's data.
    pub hero: CharacterInfo,
    /// The forced route the hero is on, for a save of the map.
    pub hero_route: Option<crate::save::SavedRoute>,
    /// The party's followers, slots 1..=5, for a save of the map.
    pub followers: Vec<FollowerPlace>,
    /// The party's followers as command 124 reads them (character IDs `-3..=-7`, in slot
    /// order): they exist with or without a sprite. Empty when the host keeps none.
    pub follower_characters: Vec<CharacterInfo>,
    /// The map events, in map order.
    pub events: Vec<CharacterInfo>,
    /// The character sheet each map event shows (its page's, or the one a
    /// command changed it to), `""` for none; one per entry of
    /// [`Self::events`].
    pub graphics: Vec<String>,
    /// The map chip each map event is drawn with, -1 for a sheet or nothing; parallel to
    /// [`Self::graphics`].
    pub tile_graphics: Vec<i32>,
    /// What the engine tracks of each map event beyond its character: the
    /// page shown, options, speeds, opacity, height; one per entry of
    /// [`Self::events`].
    pub looks: Vec<LiveEvent>,
    /// The forced route each map event is on, in the same order as [`Self::events`].
    pub event_routes: Vec<Option<crate::save::SavedRoute>>,
    /// The pages of the map's events, for a save of the map.
    pub pages: MapEventPages,
    /// Pixels per tile, for the screen position fields.
    pub tile_size: i32,
    /// The screen's top-left corner on the map, in pixels (the camera,
    /// scroll included).
    pub camera: (i32, i32),
    /// The visible screen's width and height in pixels, for field 11
    /// (`(0, 0)` when unknown: every character then reads as on screen).
    pub screen: (i32, i32),
    /// The map's tiles, for command 124's map coordinate form.
    pub grid: Arc<MapGrid>,
    /// The hero has the "1x1 Hitbox" (the search obstacle table's entry for the hero,
    /// [`crate::find_path`]).
    pub hero_full_hitbox: bool,
    /// The map wraps on its x / y axis, which `FIND_PATH_DIR` follows when the
    /// command names no loop.
    pub map_loop: (bool, bool),
    /// The characters the screen mask clips (followers `-7..=-3`, hero `-2`, map events):
    /// what a save keeps of command 290 target 3 types 7 / 8.
    pub masked_characters: std::collections::BTreeSet<i32>,
    /// `Game.dat`'s era capabilities ([`crate::SystemInfo::compat`]), which the historical
    /// gates read; [`CompatProfile::latest`] opens them all.
    pub compat: CompatProfile,
}

/// Who `id` names in command 124's character form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharacterLookup<'a> {
    /// The character that was found.
    Found(&'a CharacterInfo),
    /// No such character: the command reads -1.
    Missing,
    /// A follower the core holds no character for ([`MapInfo::follower_characters`] is empty).
    Follower,
}

impl MapInfo {
    /// The scope a command resolves variables in, for a stack frame entered on `entry_map` (none
    /// for a list started by hand) running a common event (`common`) or a map event's page.
    ///
    /// A map event's self variables stay those of the map it started on, also after it moved
    /// the hero. A common event's do too below Ver 3.170, on the map shown when it was entered;
    /// from then on they are the map shown now
    /// ([`CompatProfile::common_events_follow_map`]).
    pub(crate) fn frame_scope(
        &self,
        running: EventScope,
        entry_map: Option<u32>,
        common: bool,
    ) -> EventScope {
        match entry_map {
            Some(map_id) if !(common && self.compat.common_events_follow_map) => {
                EventScope { map_id, ..running }
            }
            _ => self.current_scope(running),
        }
    }

    /// `running`'s event on the map shown now. Before the first map is published, `running`.
    pub(crate) fn current_scope(&self, running: EventScope) -> EventScope {
        if self.tile_size == 0 {
            return running;
        }
        EventScope {
            map_id: self.map_id,
            ..running
        }
    }
}

impl MapInfo {
    /// Shows `shadows` as the hero's and the followers' shadow fields, as the
    /// character queries read them (-1 for none).
    pub(crate) fn show_shadows(&mut self, shadows: &CharacterShadows) {
        self.hero.shadow = shadow_info_value(shadows.hero);
        for (slot, follower) in self.follower_characters.iter_mut().enumerate() {
            follower.shadow = shadow_info_value(shadows.follower(slot));
        }
    }

    /// Shows `shadow` as map event `event_id`'s shadow number, as the character queries read
    /// it. An event showing no page keeps reading 0.
    pub(crate) fn show_event_shadow(&mut self, event_id: u32, shadow: u8) {
        if let Some(character) = self.events.iter_mut().find(|character| {
            character
                .event
                .is_some_and(|event| event.id == event_id && event.page.is_some())
        }) {
            character.shadow = shadow_info_value(shadow);
        }
    }

    /// Shows `direction` (numpad) as the way map event `event_id` faces, as the character
    /// queries read it.
    pub(crate) fn show_event_direction(&mut self, event_id: u32, direction: u8) {
        if let Some(character) = self
            .events
            .iter_mut()
            .find(|character| character.event.is_some_and(|event| event.id == event_id))
        {
            character.direction = direction;
        }
    }

    /// Puts party follower `follower` at rest on half tile `at` at once, as command 130 does
    /// before the runner places the real follower, so a command 124 on the next command reads
    /// the new place. `false` when the map information has no such follower.
    pub fn place_follower(&mut self, follower: usize, at: HalfPoint) -> bool {
        let (quarter, tag) = self.rest_values(at);
        let Some(character) = self.follower_characters.get_mut(follower) else {
            return false;
        };
        rest_character(character, at, quarter, tag);
        if let Some(place) = self.followers.get_mut(follower) {
            place.position = at;
        }
        true
    }

    /// Puts map event `event_id` at rest on half tile `at` at once, as command 130 does before
    /// the runner places the real actor. `false` when the map information has no such event.
    pub fn place_event(&mut self, event_id: u32, at: HalfPoint) -> bool {
        let (quarter, tag) = self.rest_values(at);
        let Some(character) = self
            .events
            .iter_mut()
            .find(|e| e.event.is_some_and(|event| event.id == event_id))
        else {
            return false;
        };
        rest_character(character, at, quarter, tag);
        true
    }

    /// The drawn position in quarter pixels and the terrain tag of the tile holding half tile
    /// `at`, for a character standing still there.
    fn rest_values(&self, at: HalfPoint) -> ((i32, i32), i32) {
        let quarter = |half: i32| half.wrapping_mul(self.tile_size).wrapping_mul(2);
        let tag = self.terrain_tag(at.x.div_euclid(2), at.y.div_euclid(2));
        ((quarter(at.x), quarter(at.y)), tag)
    }

    /// The terrain tag of tile `(x, y)` (the highest layer with one), 0 for
    /// none and off the map.
    pub fn terrain_tag(&self, x: i32, y: i32) -> i32 {
        let grid = &*self.grid;
        grid.cell(x, y)
            .and_then(|cell| grid.tags.get(cell))
            .map_or(0, |&tag| i32::from(tag))
    }

    /// The ID of the map event standing on tile `(x, y)`, skipping erased
    /// ones.
    pub fn event_at(&self, x: i32, y: i32) -> Option<u32> {
        self.events
            .iter()
            .filter(|c| c.event.is_some_and(|e| !e.erased))
            .find(|c| (c.position.x.div_euclid(2), c.position.y.div_euclid(2)) == (x, y))
            .and_then(|c| c.event.map(|e| e.id))
    }

    /// Whether a character could stand on tile `(x, y)`: it is on the map,
    /// its tiles are open and no solid map event is on it.
    ///
    /// Provisional: the tile test is "open on all four edges".
    pub fn is_tile_passable(&self, x: i32, y: i32) -> bool {
        let half = HalfPoint::of_tile(x, y);
        self.is_raw_tile_passable(x, y)
            && !self.solid_events().any(|c| {
                if self.compat.passability_footprint {
                    self.is_in_the_way(c, half, false)
                } else {
                    (c.position.x.div_euclid(2), c.position.y.div_euclid(2)) == (x, y)
                }
            })
    }

    /// The map events a passability read counts.
    fn solid_events(&self) -> impl Iterator<Item = &CharacterInfo> {
        self.events
            .iter()
            .filter(|c| c.solid && c.event.is_none_or(|e| !e.erased))
    }

    /// Whether `character` is in the way of a read of half tile `at` (of the tile at `at`,
    /// its top left half tile, unless `half_read`), for
    /// [`crate::compat::CompatProfile::passability_footprint`].
    fn is_in_the_way(&self, character: &CharacterInfo, at: HalfPoint, half_read: bool) -> bool {
        // Coordinates meet across the map on a looping axis, and in older games on any.
        let every_side = self.compat.event_edges_wrap_every_side;
        let meets = |a: i32, b: i32, tiles: i32, loops: bool| {
            a == b
                || ((loops || every_side)
                    && tiles
                        .checked_mul(2)
                        .filter(|&halves| halves > 0)
                        .is_some_and(|halves| a.wrapping_sub(b).rem_euclid(halves) == 0))
        };
        let HalfPoint { x, y } = character.position;
        let in_column = |column| meets(column, x, self.grid.size.0, self.map_loop.0);
        let on_row = |row| meets(row, at.y, self.grid.size.1, self.map_loop.1);
        let below = y.wrapping_add(1);
        let rows = if !self.compat.passability_feet_row {
            on_row(y) || (character.full_hitbox && on_row(below))
        } else if character.full_hitbox && (on_row(y) || on_row(below)) {
            true
        } else if half_read {
            on_row(below)
        } else {
            // A tile's read takes the feet row's tile.
            on_row(below.wrapping_sub(below % 2))
        };
        rows && (in_column(at.x) || in_column(at.x.wrapping_sub(1)))
    }

    /// Whether the tiles at `(x, y)` alone let a character in on all four
    /// edges, whatever map event stands there (command 124 sub-mode 2).
    pub fn is_raw_tile_passable(&self, x: i32, y: i32) -> bool {
        let grid = &*self.grid;
        grid.cell(x, y)
            .and_then(|cell| grid.passable.get(cell))
            .copied()
            .unwrap_or(false)
    }

    /// Whether a character could stand on half tile `(x, y)`: the tiles under it let it in
    /// ([`Self::is_half_tile_raw_passable`]) and no solid map event is in the way there.
    pub fn is_half_tile_passable(&self, x: i32, y: i32) -> bool {
        let Some((x, y)) = self.wrap_half_tile(x, y) else {
            return false;
        };
        self.is_half_tile_raw_passable(x, y)
            && !self.solid_events().any(|c| {
                if self.compat.passability_footprint {
                    self.is_in_the_way(c, HalfPoint { x, y }, true)
                } else {
                    self.wrap_half_tile(c.position.x, c.position.y) == Some((x, y))
                }
            })
    }

    /// Whether the tiles under half tile `(x, y)` alone let a character in (command 124
    /// sub-mode 2 in half-tile units).
    ///
    /// The tile holding the half tile is read from the top layer down, skipping the blank
    /// slot 0 (a cell with no tile takes slot 0's flags). The first tile that does not defer
    /// to the layer below decides: a tile blocked on all four edges blocks; a quarter tile
    /// blocks only the quarter the half tile falls in; any other tile is open. A half tile
    /// off the map blocks, except on an axis the map loops on, which wraps. A grid with no
    /// tileset answers with its whole-tile passability.
    pub fn is_half_tile_raw_passable(&self, x: i32, y: i32) -> bool {
        let Some((x, y)) = self.wrap_half_tile(x, y) else {
            return false;
        };
        let (tile_x, tile_y) = (x.div_euclid(2), y.div_euclid(2));
        let grid = &*self.grid;
        let Some(tileset) = &grid.tileset else {
            return self.is_raw_tile_passable(tile_x, tile_y);
        };
        let slots = stack_slots_or_slot_zero(
            (0..grid.layers)
                .rev()
                .filter_map(|layer| self.tile_id(tile_x, tile_y, layer))
                .filter(|&slot| slot != 0)
                .filter_map(|slot| usize::try_from(slot).ok()),
        );
        for slot in slots {
            // A slot the tileset does not define blocks, unless the set passes.
            let listed = tileset
                .passability
                .get(slot)
                .map(|&flags| flags.cast_unsigned());
            let Some(flags) = listed.or(grid.past_end_passes.then_some(PAST_END_FLAGS)) else {
                return false;
            };
            if flags & passability::ALL_BLOCKED == passability::ALL_BLOCKED {
                return false;
            }
            if flags & passability::MATCH_LAYER_BELOW != 0 {
                continue;
            }
            if flags & passability::QUARTER_TILE != 0 {
                let quarter = match (x.rem_euclid(2), y.rem_euclid(2)) {
                    (0, 0) => passability::UP_BLOCKED,
                    (0, _) => passability::LEFT_BLOCKED,
                    (_, 0) => passability::RIGHT_BLOCKED,
                    _ => passability::DOWN_BLOCKED,
                };
                return flags & quarter == 0;
            }
            if flags & passability::STAR_ABOVE != 0 {
                continue;
            }
            return true;
        }
        true
    }

    /// Half tile `(x, y)` brought onto the map: wrapped on an axis the map loops on, `None`
    /// where it lies off the map on one it does not.
    fn wrap_half_tile(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let wrap = |value: i32, tiles: i32, loops: bool| {
            let halves = tiles.checked_mul(2).filter(|&halves| halves > 0)?;
            if loops {
                Some(value.rem_euclid(halves))
            } else {
                (0..halves).contains(&value).then_some(value)
            }
        };
        Some((
            wrap(x, self.grid.size.0, self.map_loop.0)?,
            wrap(y, self.grid.size.1, self.map_loop.1)?,
        ))
    }

    /// The editor tile slot ([`raw_tile_to_slot`]) of the highest layer's
    /// tile at `(x, y)` that is not slot 0, 0 when every layer is empty,
    /// `None` off the map.
    pub fn top_tile_id(&self, x: i32, y: i32) -> Option<i32> {
        (0..self.grid.layers)
            .rev()
            .filter_map(|layer| self.tile_id(x, y, layer))
            .find(|&slot| slot != 0)
            .or_else(|| self.tile_id(x, y, 0).map(|_| 0))
    }

    /// The tag number of the tile at `(x, y)` on `layer`, `None` off the map
    /// or the layers.
    pub fn tile_tag_layer(&self, x: i32, y: i32, layer: usize) -> Option<i32> {
        let grid = &*self.grid;
        let tag = *grid.layer_tags.get(grid.layer_cell(x, y, layer)?)?;
        Some(i32::from(tag))
    }

    /// The editor tile slot ([`raw_tile_to_slot`]) of tile `(x, y)` on
    /// `layer`, `None` off the map or the layers.
    pub fn tile_id(&self, x: i32, y: i32, layer: usize) -> Option<i32> {
        let grid = &*self.grid;
        let raw = *grid.tiles.get(grid.layer_cell(x, y, layer)?)?;
        Some(raw_tile_to_slot(raw, self.compat.extended_autotile_slots))
    }

    /// The character `id` names: `-1` the map event
    /// `this_event` (missing when the command runs outside a map event's
    /// scope), `-2` the hero, `-3..=-7` the followers, `0`
    /// and above a map event by ID (missing when the map has none).
    pub fn character(&self, id: i32, this_event: Option<u32>) -> CharacterLookup<'_> {
        let event_id = match id {
            character_id::HERO => return CharacterLookup::Found(&self.hero),
            character_id::THIS_EVENT => this_event,
            _ if character_id::FOLLOWERS.contains(&id) => {
                return usize::try_from(character_id::FIRST_FOLLOWER.saturating_sub(id))
                    .ok()
                    .and_then(|slot| self.follower_characters.get(slot))
                    .map_or(CharacterLookup::Follower, CharacterLookup::Found);
            }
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

    /// Field `field` of `character` (as in Game.exe):
    ///
    /// - `0` / `1`: `(position / 2 + width) % width` (the tile, wrapped by
    ///   the map's size), likewise Y;
    /// - `2` / `3`: `(position + 2·width) % (2·width)`;
    /// - `5`: the direction;
    /// - `6` / `7`: the middle of the tile across and its bottom edge less
    ///   the lift down, on the screen, from the drawn pixel position
    ///   ([`CharacterInfo::quarter_pixel`]), which moves every tick of a step;
    /// - `8` / `9`: the shadow sprite and the tile tag at the feet;
    /// - `10`: a map event's ID;
    /// - `12`: a map event's page + 1, 0 when none holds;
    /// - `13`: a map event's trigger, -1 when no page holds (adjusted
    ///   version 230 or more);
    /// - `14` / `15`: a map event's range extension, 0 when no page holds;
    /// - `12..=15` read 0 for the hero;
    /// - `18` / `19`: the sheet's columns and rows; `20`: the number of the cell drawn,
    ///   counted from 1 row by row; `26`: the opacity; the other fields of `21..=30` read 0;
    /// - `31` / `32`: 1 for a fixed direction / drawn above characters, 0 otherwise and on
    ///   builds before 3.736;
    /// - fields above 32 (and below 0) read 0.
    ///
    /// - `4`: the lift off the ground; `16`: the animation pattern drawn;
    ///   `17`: 1 while moving, from the walking flag and the movement history; -1 for a map
    ///   event that is not erased and shows no page;
    /// - `11`: 1 when the drawn position (fields 6 and 7) is inside the
    ///   screen;
    ///
    /// `None` (not answered) for the hero's event ID.
    pub fn character_field(&self, character: &CharacterInfo, field: i32) -> Option<i32> {
        self.character_field_with(character, field, FieldEffects::ScreenOnly)
    }

    /// [`Self::character_field`], counting the effects on the character as `effects` says.
    // lint-complexity: allow(reason = "flat table: one arm per command 124 character field")
    pub fn character_field_with(
        &self,
        character: &CharacterInfo,
        field: i32,
        effects: FieldEffects,
    ) -> Option<i32> {
        use character_field::{
            ABOVE_CHARACTERS, ACTIVE_PAGE, ANIMATION_PATTERN, CHIP_COLS, CHIP_ROWS, DIRECTION,
            DIRECTION_FIXED, EVENT_ID, HEIGHT, LAST, MOVING, ON_SCREEN, OPACITY, PRECISE_X,
            PRECISE_Y, RANGE_X, RANGE_Y, RUN_TYPE, SCREEN_X, SCREEN_Y, SHADOW, TILE_TAG,
            TOTAL_PATTERNS, X, Y,
        };
        let (width, height) = self.size;
        let HalfPoint { x, y } = character.position;
        let event = character.event.as_ref();
        // A map with no size (a bare snapshot) wraps nothing; dividing by it would fail.
        let unsized_map = self.size == (0, 0);
        Some(match field {
            X | Y | PRECISE_X | PRECISE_Y if unsized_map => match field {
                X => x / 2,
                Y => y / 2,
                PRECISE_X => x,
                _ => y,
            },
            X => wrap(x / 2, width)?,
            Y => wrap(y / 2, height)?,
            PRECISE_X => wrap(x, width.wrapping_mul(2))?,
            PRECISE_Y => wrap(y, height.wrapping_mul(2))?,
            SCREEN_X => self.screen_point(character, effects).0,
            SCREEN_Y => self.screen_point(character, effects).1,
            HEIGHT => character.lift,
            ON_SCREEN => i32::from(self.on_screen(character, effects)),
            ANIMATION_PATTERN => character.pattern,
            MOVING => self.moving_field(character),
            SHADOW => character.shadow,
            TILE_TAG => character.tile_tag,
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
            CHIP_COLS => character.sheet.divisions().0,
            CHIP_ROWS => character.sheet.divisions().1,
            TOTAL_PATTERNS => character.sheet.cell(character.direction, character.pattern),
            // Not clamped to the range a picture can show.
            OPACITY if effects == FieldEffects::Included => {
                i32::from(character.opacity).saturating_add(character.opacity_offset)
            }
            OPACITY => i32::from(character.opacity),
            DIRECTION_FIXED => {
                i32::from(self.compat.direction_above_fields && character.direction_fixed)
            }
            ABOVE_CHARACTERS => {
                i32::from(self.compat.direction_above_fields && character.above_characters)
            }
            // 21..=LAST have no editor name and read 0.
            21..=LAST => 0,
            _ if !(0..=LAST).contains(&field) => 0,
            _ => return None,
        })
    }
}

impl MapInfo {
    /// Field 17. The hero, a follower and an erased map event count the whole movement history,
    /// so a walk reads 1 across tile boundaries; any other map event counts only the step under
    /// way and this tick's delta, and reads -1 without a page.
    fn moving_field(&self, character: &CharacterInfo) -> i32 {
        let moving = match character.event {
            Some(event) if !event.erased => {
                if event.page.is_none() {
                    return -1;
                }
                character.moving || character.motion.cur_delta
            }
            _ => character.moving || character.motion.recent(self.compat.moving_grace_window),
        };
        i32::from(moving)
    }

    /// Whether the character's drawn screen position (fields 6 and 7) is
    /// inside the screen; a map that does not know its screen size has
    /// every character on it.
    fn on_screen(&self, character: &CharacterInfo, effects: FieldEffects) -> bool {
        let (width, height) = self.screen;
        if width <= 0 || height <= 0 {
            return true;
        }
        let (x, y) = self.screen_point(character, effects);
        (0..width).contains(&x) && (0..height).contains(&y)
    }

    /// Fields 6 and 7: the drawn position less the camera, in quarter pixels divided by 4
    /// (C division, toward zero), then the middle of the tile across and its bottom edge
    /// less the lift down, and the shake unless `effects` leaves it out.
    fn screen_point(&self, character: &CharacterInfo, effects: FieldEffects) -> (i32, i32) {
        let tile = self.tile_size;
        let shake = if effects == FieldEffects::Excluded {
            (0, 0)
        } else {
            character.shake
        };
        (
            quarter_to_pixels(character.quarter_pixel.0, self.camera.0)
                .wrapping_add(tile / 2)
                .wrapping_add(shake.0),
            quarter_to_pixels(character.quarter_pixel.1, self.camera.1)
                .wrapping_add(tile)
                .wrapping_sub(character.lift)
                .wrapping_add(shake.1),
        )
    }
}

/// A drawn position in quarter pixels less the camera in pixels, in whole
/// pixels truncated toward zero (Game.exe keeps both in quarter pixels and
/// divides by 4).
fn quarter_to_pixels(quarter: i32, camera: i32) -> i32 {
    quarter.wrapping_sub(camera.wrapping_mul(4)) / 4
}

/// `(value + size) % size` in 32-bit arithmetic, as Game.exe; `None` for an empty map.
fn wrap(value: i32, size: i32) -> Option<i32> {
    value.wrapping_add(size).checked_rem(size)
}

/// Page index `index` counted from 1.
fn page_number(index: usize) -> i32 {
    i32::try_from(index).map_or(i32::MAX, |i| i.saturating_add(1))
}

/// Sets `character` at rest on `at`, drawn at `quarter` (quarter pixels) over a tile tagged `tag`.
const fn rest_character(
    character: &mut CharacterInfo,
    at: HalfPoint,
    quarter: (i32, i32),
    tag: i32,
) {
    character.position = at;
    character.quarter_pixel = quarter;
    character.moving = false;
    character.tile_tag = tag;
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
            ..CharacterInfo::default()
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
                ..CharacterInfo::default()
            },
            events: vec![event(4, 10, 6, Some(1)), event(9, 3, 7, None)],
            ..MapInfo::default()
        }
    }

    fn found(lookup: CharacterLookup<'_>) -> &CharacterInfo {
        match lookup {
            CharacterLookup::Found(character) => character,
            other => panic!("expected a character, got {other:?}"),
        }
    }

    #[test]
    fn the_effect_option_decides_which_effects_a_character_read_counts() {
        let map = MapInfo {
            tile_size: 32,
            screen: (320, 240),
            ..map()
        };
        let character = CharacterInfo {
            quarter_pixel: (400, 240),
            shake: (4, -6),
            opacity: 200,
            opacity_offset: -250,
            ..CharacterInfo::default()
        };
        let read = |effects| [6, 7, 26].map(|f| map.character_field_with(&character, f, effects));
        assert_eq!(
            read(FieldEffects::ScreenOnly),
            [Some(120), Some(86), Some(200)]
        );
        assert_eq!(
            read(FieldEffects::Included),
            [Some(120), Some(86), Some(-50)]
        );
        assert_eq!(
            read(FieldEffects::Excluded),
            [Some(116), Some(92), Some(200)]
        );
        // "On screen" follows the screen position: the shake alone takes this one off it.
        let leaving = CharacterInfo {
            quarter_pixel: (1200, 240),
            shake: (8, 0),
            ..character
        };
        let on_screen = |effects| map.character_field_with(&leaving, 11, effects);
        assert_eq!(on_screen(FieldEffects::Included), Some(0));
        assert_eq!(on_screen(FieldEffects::Excluded), Some(1));
    }

    #[test]
    fn field_20_numbers_the_cell_drawn() {
        let map = map();
        let cell = |sheet, direction, pattern| {
            let character = CharacterInfo {
                sheet,
                direction,
                pattern,
                ..CharacterInfo::default()
            };
            [18, 19, 20].map(|f| map.character_field(&character, f).unwrap_or(-1))
        };
        let sheet = |patterns, eight_directions| DrawnSheet::Sheet {
            patterns,
            eight_directions,
        };
        assert_eq!(cell(sheet(3, false), 2, 1), [3, 4, 2]);
        assert_eq!(cell(sheet(3, false), 6, 2), [3, 4, 9]);
        assert_eq!(cell(sheet(5, false), 8, 2), [5, 4, 18]);
        assert_eq!(cell(sheet(3, true), 4, 0), [6, 4, 7]);
        assert_eq!(cell(sheet(3, true), 1, 0), [6, 4, 4]);
        assert_eq!(cell(sheet(3, true), 9, 2), [6, 4, 24]);
        assert_eq!(cell(DrawnSheet::Chip, 2, 1), [1, 1, 1]);
        assert_eq!(cell(DrawnSheet::None, 2, 1), [0, 0, 0]);
    }

    #[test]
    fn half_shifted_events_block_across_the_map_before_ver_3_73_9() {
        // Half tile (-1, -1) is off a 20 x 15 map's top left corner.
        let shifted = CharacterInfo {
            solid: true,
            ..event(5, 39, -1, Some(0))
        };
        let at = |version, map_loop| MapInfo {
            events: vec![shifted],
            map_loop,
            compat: CompatProfile::from_adjusted_version(version, 0xC4),
            grid: Arc::new(MapGrid {
                size: (20, 15),
                passable: vec![true; 300],
                ..MapGrid::default()
            }),
            ..map()
        };
        // Without the 1x1 hitbox the feet row is the one below the event's position: -1 + 1
        // is the top row, so the head row read of older data shows the wrap.
        let old = at(339, (false, false));
        assert!(!old.is_half_tile_passable(39, 29), "up on the top row");
        assert!(
            !old.is_half_tile_passable(0, 29),
            "and right on the last column"
        );
        let new = at(373, (false, false));
        assert!(new.is_half_tile_passable(39, 29));
        assert!(new.is_half_tile_passable(0, 29));
    }

    /// A 20 x 15 open floor with one solid event at half tile `(10, 10)`, read by a runtime
    /// `minor` (3.x) on data of `version`.
    fn footprint_map(version: i32, minor: Option<u16>, full_hitbox: bool, x: i32) -> MapInfo {
        let exe = minor.map(|minor| wolf_parsers::ExeVersion { major: 3, minor });
        MapInfo {
            events: vec![CharacterInfo {
                solid: true,
                full_hitbox,
                ..event(5, x, 10, Some(0))
            }],
            compat: CompatProfile::from_adjusted_version(version, 0xC4).with_executable(exe),
            grid: Arc::new(MapGrid {
                size: (20, 15),
                passable: vec![true; 300],
                ..MapGrid::default()
            }),
            ..map()
        }
    }

    /// The half tiles around `(10, 10)` that read as blocked, as `(x, y)`.
    fn blocked_half_tiles(map: &MapInfo) -> Vec<(i32, i32)> {
        (8..=13)
            .flat_map(|y| (8..=13).map(move |x| (x, y)))
            .filter(|&(x, y)| !map.is_half_tile_passable(x, y))
            .collect()
    }

    #[test]
    fn an_event_is_two_half_tiles_wide_in_a_passability_read() {
        // Data 3.40 and later on a runtime from 3.553: the feet row, and the row above it
        // with "1x1 Hitbox".
        let new = |full| blocked_half_tiles(&footprint_map(369, None, full, 10));
        assert_eq!(new(false), [(10, 11), (11, 11)]);
        assert_eq!(new(true), [(10, 10), (11, 10), (10, 11), (11, 11)]);
        // Older data or an older runtime: the head row without the hitbox.
        for map in [
            footprint_map(339, None, false, 10),
            footprint_map(350, Some(552), false, 10),
        ] {
            assert_eq!(blocked_half_tiles(&map), [(10, 10), (11, 10)]);
        }
        assert_eq!(
            blocked_half_tiles(&footprint_map(350, Some(553), false, 10)),
            [(10, 11), (11, 11)]
        );
        // A v2 game keeps the exact half tile.
        assert_eq!(
            blocked_half_tiles(&footprint_map(224, None, false, 10)),
            [(10, 10)]
        );
    }

    #[test]
    fn a_half_shifted_event_blocks_the_tile_to_its_right_in_a_whole_tile_read() {
        // An event on whole tiles blocks its own tile alone under every rule.
        for version in [224, 339, 373] {
            let map = footprint_map(version, None, false, 10);
            assert_eq!(
                [(4, 5), (5, 5), (6, 5)].map(|(x, y)| map.is_tile_passable(x, y)),
                [true, false, true],
                "{version}"
            );
        }
        // Half a tile left of it (x = 9): a 3.x read gives the tile to the right.
        for (version, open) in [
            (224, [false, true]),
            (339, [true, false]),
            (373, [true, false]),
        ] {
            let map = footprint_map(version, None, false, 9);
            assert_eq!(
                [(4, 5), (5, 5)].map(|(x, y)| map.is_tile_passable(x, y)),
                open,
                "{version}"
            );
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
        // The standard sheet is 3 x 4; field 20 is the cell drawn (row 3 facing up, row 1
        // facing left, the left column); the unnamed fields but the opacity read 0.
        assert_eq!(
            [18, 19, 20, 21, 30].map(|f| read(hero, f)),
            [Some(3), Some(4), Some(10), Some(0), Some(0)]
        );
        assert_eq!(read(&map.events[1], 20), Some(4));
        // Beyond the switch: 0; unconfirmed state: not answered.
        assert_eq!(
            [31, -1, 4, 17].map(|f| read(hero, f)),
            [Some(0), Some(0), Some(0), Some(0)]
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
        // Without a size (a bare map in a unit test) the coordinates are
        // read as they stand, where the map's size would have wrapped them.
        map.size = (0, 0);
        assert_eq!(
            [0, 1, 2, 3].map(|f| map.character_field(&hero, f)),
            [Some(-1), Some(15), Some(-2), Some(31)]
        );
    }

    /// The hero of [`map`] on tile (7, 11) of 16-pixel tiles, at rest: its
    /// drawn position in quarter pixels.
    fn hero_at_rest(map: &MapInfo) -> CharacterInfo {
        CharacterInfo {
            quarter_pixel: (4 * 112, 4 * 176),
            ..map.hero
        }
    }

    #[test]
    fn screen_position_follows_the_camera_and_the_lift() {
        // The drawn position less the camera, the middle of the tile across
        // and its bottom edge down, minus the lift.
        let mut map = map();
        map.tile_size = 16;
        map.camera = (32, 16);
        let mut hero = hero_at_rest(&map);
        // Tile (7, 11): x 112..128, y 176..192.
        assert_eq!(map.character_field(&hero, 6), Some(120 - 32));
        assert_eq!(map.character_field(&hero, 7), Some(192 - 16));
        hero.lift = 3;
        assert_eq!(map.character_field(&hero, 7), Some(192 - 16 - 3));
    }

    #[test]
    fn screen_position_follows_the_drawn_pixel_not_the_half_tile() {
        // A step right of a tile: the half-tile position is already at the
        // destination, the drawn position is 4 pixels along.
        let mut map = map();
        map.tile_size = 16;
        map.camera = (32, 16);
        let mut hero = hero_at_rest(&map);
        hero.position.x += 2;
        assert_eq!(map.character_field(&hero, 6), Some(120 - 32));
        hero.quarter_pixel.0 += 4 * 4;
        assert_eq!(map.character_field(&hero, 6), Some(120 - 32 + 4));
        // Down: the same for Y.
        hero.position.y += 2;
        hero.quarter_pixel.1 += 4 * 3;
        assert_eq!(map.character_field(&hero, 7), Some(192 - 16 + 3));
    }

    #[test]
    fn screen_position_truncates_quarter_pixels_toward_zero() {
        // Game.exe divides the quarter pixels by 4 with C division: a
        // fraction of a pixel left of the screen's edge rounds toward zero.
        let mut map = map();
        map.tile_size = 16;
        map.camera = (100, 200);
        let mut hero = hero_at_rest(&map);
        // 98.5 px on the map, 1.5 px left of the camera: -1, not -2.
        hero.quarter_pixel = (4 * 98 + 2, 4 * 198 + 2);
        assert_eq!(map.character_field(&hero, 6), Some(-1 + 8));
        assert_eq!(map.character_field(&hero, 7), Some(-1 + 16));
        // 101.75 px: 1.75 px right of the camera: 1.
        hero.quarter_pixel = (4 * 101 + 3, 4 * 201 + 3);
        assert_eq!(map.character_field(&hero, 6), Some(1 + 8));
        assert_eq!(map.character_field(&hero, 7), Some(1 + 16));
    }

    #[test]
    fn shadow_and_tile_tag_are_read_from_the_character() {
        let map = map();
        let character = CharacterInfo {
            shadow: -1,
            tile_tag: 7,
            ..map.hero
        };
        assert_eq!(map.character_field(&character, 8), Some(-1));
        assert_eq!(map.character_field(&character, 9), Some(7));
        assert_eq!(map.character_field(&map.hero, 8), Some(0));
        assert_eq!(map.character_field(&map.hero, 9), Some(0));
    }

    /// A 4 x 3 map of 2 layers: layer 0 holds tile `10 + cell`, layer 1 the
    /// tile `20` at cell 5 only (`NO_TILE` elsewhere); cell 5 carries tag 3,
    /// cell 6 is a wall.
    fn gridded() -> MapInfo {
        let mut tiles: Vec<u32> = (0..12).map(|cell| 10 + cell).collect();
        tiles.extend((0..12).map(|cell| if cell == 5 { 20 } else { NO_TILE }));
        let mut tags = vec![0; 12];
        tags[5] = 3;
        // Layer 0 tags cell 5 with 2, layer 1 with 3 (the cell's tag).
        let mut layer_tags = vec![0; 24];
        layer_tags[5] = 2;
        layer_tags[12 + 5] = 3;
        let mut passable = vec![true; 12];
        passable[6] = false;
        MapInfo {
            size: (4, 3),
            grid: Arc::new(MapGrid {
                size: (4, 3),
                layers: 2,
                tiles,
                tags,
                layer_tags,
                passable,
                tag_numbers: Arc::default(),
                tileset: None,
                past_end_passes: false,
            }),
            events: vec![
                CharacterInfo {
                    solid: true,
                    ..event(4, 2, 2, Some(0)) // tile (1, 1)
                },
                CharacterInfo {
                    solid: false,
                    ..event(9, 6, 0, Some(0)) // tile (3, 0)
                },
                CharacterInfo {
                    solid: true,
                    event: Some(EventInfo {
                        erased: true,
                        ..event(11, 0, 0, Some(0)).event.unwrap()
                    }),
                    ..event(11, 0, 0, Some(0)) // tile (0, 0), erased
                },
            ],
            ..MapInfo::default()
        }
    }

    #[test]
    fn terrain_tag_is_the_cells_tag_and_zero_off_the_map() {
        let map = gridded();
        assert_eq!(map.terrain_tag(1, 1), 3);
        assert_eq!(map.terrain_tag(0, 0), 0);
        assert_eq!((map.terrain_tag(-1, 0), map.terrain_tag(4, 0)), (0, 0));
    }

    #[test]
    fn event_at_finds_unerased_events_by_tile() {
        let map = gridded();
        assert_eq!(map.event_at(1, 1), Some(4));
        assert_eq!(map.event_at(3, 0), Some(9));
        assert_eq!(map.event_at(0, 0), None, "erased");
        assert_eq!(map.event_at(2, 2), None);
    }

    #[test]
    fn passability_needs_open_tiles_and_no_solid_event() {
        let map = gridded();
        assert!(map.is_tile_passable(0, 0), "erased events do not block");
        assert!(map.is_tile_passable(3, 0), "pass-through event");
        assert!(!map.is_tile_passable(1, 1), "solid event");
        assert!(!map.is_tile_passable(2, 1), "wall");
        assert!(!map.is_tile_passable(-1, 0) && !map.is_tile_passable(0, 3));
    }

    #[test]
    fn tile_only_passability_ignores_the_events_standing_on_it() {
        let map = gridded();
        assert!(map.is_raw_tile_passable(1, 1), "solid event is not a tile");
        assert!(!map.is_raw_tile_passable(2, 1), "wall");
        assert!(!map.is_raw_tile_passable(-1, 0) && !map.is_raw_tile_passable(0, 3));
    }

    #[test]
    fn the_top_chip_is_the_highest_layer_with_a_tile() {
        let map = MapInfo {
            compat: CompatProfile::v224(),
            ..gridded()
        };
        assert_eq!(map.top_tile_id(0, 0), Some(26), "only layer 0 has one");
        assert_eq!(map.top_tile_id(1, 1), Some(36), "layer 1 covers layer 0");
        assert_eq!(map.top_tile_id(4, 0), None, "off the map");
    }

    #[test]
    fn v3_base_tiles_read_past_32_autotile_slots() {
        let map = MapInfo {
            compat: CompatProfile::v300(),
            ..gridded()
        };
        assert_eq!(map.tile_id(0, 0, 0), Some(42), "base tile 10 is slot 42");
        assert_eq!(map.top_tile_id(1, 1), Some(52), "layer 1 covers layer 0");
        assert_eq!(map.tile_id(4, 0, 0), None, "off the map");
    }

    #[test]
    fn the_top_chip_skips_blank_autotiles_and_empty_cells() {
        let mut map = MapInfo {
            compat: CompatProfile::v224(),
            ..gridded()
        };
        let grid = Arc::make_mut(&mut map.grid);
        // Cell 0: a blank autotile under an empty layer 1 reads 0; cell 1:
        // base tile 0 (slot 16) under a blank autotile; cell 2: autotile 2.
        grid.tiles[0] = 104_444;
        grid.tiles[1] = 0;
        grid.tiles[12 + 1] = 104_444;
        grid.tiles[2] = 204_444;
        assert_eq!(map.top_tile_id(0, 0), Some(0), "nothing drawn");
        assert_eq!(map.top_tile_id(1, 0), Some(16), "base tile 0 is slot 16");
        assert_eq!(map.top_tile_id(2, 0), Some(1), "autotile 2 is slot 1");
    }

    #[test]
    fn raw_tile_ids_convert_to_editor_tile_slots() {
        assert_eq!(raw_tile_to_slot(0, false), 16);
        assert_eq!(raw_tile_to_slot(1, false), 17);
        assert_eq!(raw_tile_to_slot(10, false), 26);
        assert_eq!(raw_tile_to_slot(104_444, false), 0);
        assert_eq!(raw_tile_to_slot(204_444, false), 1);
        assert_eq!(raw_tile_to_slot(1_604_444, false), 15);
        assert_eq!(raw_tile_to_slot(NO_TILE, false), 0);
    }

    #[test]
    fn v3_raw_tile_ids_convert_past_32_autotile_slots() {
        assert_eq!(raw_tile_to_slot(0, true), 32);
        assert_eq!(raw_tile_to_slot(11, true), 43);
        assert_eq!(raw_tile_to_slot(34, true), 66);
        assert_eq!(raw_tile_to_slot(104_444, true), 0);
        assert_eq!(raw_tile_to_slot(1_704_444, true), 16);
        assert_eq!(raw_tile_to_slot(3_204_444, true), 31);
        assert_eq!(raw_tile_to_slot(NO_TILE, true), 0);
    }

    #[test]
    fn tile_tags_are_read_per_layer() {
        let map = gridded();
        assert_eq!(map.tile_tag_layer(1, 1, 0), Some(2));
        assert_eq!(map.tile_tag_layer(1, 1, 1), Some(3));
        assert_eq!(map.tile_tag_layer(0, 0, 1), Some(0), "untagged");
        assert_eq!(map.tile_tag_layer(1, 1, 2), None, "no third layer");
        assert_eq!(map.tile_tag_layer(4, 0, 0), None, "off the map");
    }

    #[test]
    fn height_pattern_and_moving_are_read_from_the_character() {
        let map = map();
        let character = CharacterInfo {
            lift: 5,
            pattern: 2,
            moving: true,
            ..map.hero
        };
        assert_eq!(map.character_field(&character, 4), Some(5));
        assert_eq!(map.character_field(&character, 16), Some(2));
        assert_eq!(map.character_field(&character, 17), Some(1));
        assert_eq!(map.character_field(&map.hero, 16), Some(0));
        assert_eq!(map.character_field(&map.hero, 17), Some(0));
    }

    #[test]
    fn on_screen_tests_the_drawn_position_against_the_viewport() {
        let mut map = map();
        map.tile_size = 16;
        map.camera = (32, 16);
        map.screen = (320, 240);
        let mut hero = hero_at_rest(&map);
        // Screen position (88, 160): inside.
        assert_eq!(map.character_field(&hero, 11), Some(1));
        // Left of the camera: screen x -8.
        hero.quarter_pixel.0 = 4 * 16;
        assert_eq!(map.character_field(&hero, 11), Some(0));
        // Past the right edge.
        hero.quarter_pixel.0 = 4 * (32 + 320 + 4);
        assert_eq!(map.character_field(&hero, 11), Some(0));
    }

    #[test]
    fn tile_ids_are_read_per_layer() {
        let map = MapInfo {
            compat: CompatProfile::v224(),
            ..gridded()
        };
        assert_eq!(map.tile_id(0, 0, 0), Some(26));
        assert_eq!(map.tile_id(1, 1, 0), Some(31));
        assert_eq!(map.tile_id(1, 1, 1), Some(36));
        assert_eq!(map.tile_id(0, 0, 1), Some(0), "an empty cell reads 0");
        assert_eq!(map.tile_id(0, 0, 2), None, "no third layer");
        assert_eq!(map.tile_id(4, 0, 0), None, "off the map");
    }
}
