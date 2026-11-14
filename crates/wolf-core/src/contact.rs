//! Game.exe's trigger contact checks, in its position
//! units of half a tile.
//!
//! Game.exe keeps every character's position in half tiles: a map event
//! placed on tile `(x, y)` stands at `(2x, 2y)`, half a tile up or left
//! with the page options "Half-Tile Up" / "Half-Tile Left".
//! A step moves units: 1, or 2 when Game.dat settings byte 8
//! ("Default Character Movement Unit") is 1, "1 Tile".
//! By default the engine moves whole tiles ([`StepUnit::Whole`],
//! [`STEP_UNITS`] = 2), as Game.exe does with that setting; a host may run
//! the game's own unit instead ([`StepUnit::from_settings_byte`]),
//! and then [`StepUnit::Half`] steps move one unit, the faced position is
//! one unit away ([`faced`]) and the counter test reads six half positions
//! ([`crate::MapCollision::has_counter_near`]).
//!
//! An event's contact area comes from its page's "range" bytes (`+1` width,
//! `+2` height, [`WolfEventPage::contact_width`] /
//! [`WolfEventPage::contact_height`]), counted in the same half-tile units,
//! so a width of 2 reaches one tile to either side.
//!
//! "1x1 Hitbox": for map events the page option `0x20`,
//! for the hero Game.dat settings byte 9 == 1 ("Default
//! Hitbox"). It stretches the vertical tests by one unit.
//!
//! Not modelled: the pixel offsets the checks add
//! for diagonal facings (no write in the event code), and the extra
//! passes over looping maps.

use wolf_parsers::map::{WolfEventPage, page_options};

use crate::direction::Direction;

/// Position units per tile.
pub const UNITS_PER_TILE: i32 = 2;
/// Position units the engine's characters move per step: Game.exe's with "1 Tile" movement.
pub const STEP_UNITS: i32 = 2;

/// Position units a character moves per step (as in the original).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StepUnit {
    /// "0.5 Tile": one unit per step.
    Half,
    /// "1 Tile": two units per step (the engine's default).
    #[default]
    Whole,
}

impl StepUnit {
    /// The unit of Game.dat settings byte 8 "Default Character Movement
    /// Unit": `1 + (byte == 1)`, so 1 is "1 Tile" and every
    /// other value "0.5 Tile".
    pub fn from_settings_byte(byte: u8) -> Self {
        if byte == 1 { Self::Whole } else { Self::Half }
    }

    /// The unit of `units` (route commands 48 / 49 set 1 / 2).
    pub fn from_units(units: i32) -> Self {
        if units == 1 { Self::Half } else { Self::Whole }
    }

    /// Position units per step: 1 or 2.
    pub fn units(self) -> i32 {
        match self {
            Self::Half => 1,
            Self::Whole => STEP_UNITS,
        }
    }
}

/// A position in Game.exe's half-tile units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HalfPoint {
    /// Horizontal position in half tiles (two per tile).
    pub x: i32,
    /// Vertical position in half tiles (two per tile).
    pub y: i32,
}

impl HalfPoint {
    /// Tile `(x, y)`'s position.
    pub fn of_tile(x: i32, y: i32) -> Self {
        Self {
            x: x.saturating_mul(UNITS_PER_TILE),
            y: y.saturating_mul(UNITS_PER_TILE),
        }
    }

    /// The position `steps` steps of [`STEP_UNITS`] toward `direction`.
    pub fn toward(self, direction: Direction, steps: i32) -> Self {
        let (dx, dy) = direction.to_delta();
        let units = STEP_UNITS.saturating_mul(steps);
        Self {
            x: self.x.saturating_add(dx.saturating_mul(units)),
            y: self.y.saturating_add(dy.saturating_mul(units)),
        }
    }

    /// The position `units` units toward `direction`.
    pub fn toward_units(self, direction: Direction, units: i32) -> Self {
        let (dx, dy) = direction.to_delta();
        Self {
            x: self.x.saturating_add(dx.saturating_mul(units)),
            y: self.y.saturating_add(dy.saturating_mul(units)),
        }
    }

    /// The tile holding this position (Game.exe halves it).
    pub fn tile(self) -> (i32, i32) {
        (self.x / UNITS_PER_TILE, self.y / UNITS_PER_TILE)
    }
}

/// Where a map event's page places it on tile `(x, y)`: half a tile up
/// and / or left with "Half-Tile Up" (`0x40`) / "Half-Tile Left" (`0x80`),
/// `2·x − 1`. An event takes them from the page it shows: the one shown
/// when the map loads, and each page that shows later
/// ([`crate::actor::EventActor::show_page`]). Game.exe's exact rule for the
/// pages shown after the load is not confirmed; this follows the v200 captures.
pub fn placed(x: i32, y: i32, page: Option<&WolfEventPage>) -> HalfPoint {
    let shift = |option: u8| i32::from(page.is_some_and(|page| page.has_option(option)));
    let at = HalfPoint::of_tile(x, y);
    HalfPoint {
        x: at.x.saturating_sub(shift(page_options::HALF_TILE_LEFT)),
        y: at.y.saturating_sub(shift(page_options::HALF_TILE_UP)),
    }
}

/// A map event as the trigger checks see it: its position, its page's
/// contact range and hitbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventBody {
    /// The event's position in half tiles.
    pub at: HalfPoint,
    /// Contact range `(width, height)` in half tiles.
    pub range: (i32, i32),
    /// "1x1 Hitbox" (page option `0x20`).
    pub full_hitbox: bool,
}

impl EventBody {
    /// The event standing at `at` showing `page`.
    pub fn new(at: HalfPoint, page: &WolfEventPage) -> Self {
        Self {
            at,
            range: (
                i32::from(page.contact_width),
                i32::from(page.contact_height),
            ),
            full_hitbox: page.has_option(page_options::HITBOX_1X1),
        }
    }

    /// The same event standing at `at`.
    pub fn moved_to(self, at: HalfPoint) -> Self {
        Self { at, ..self }
    }

    fn reach_x(&self, from: i32, slack: i32) -> bool {
        let reach = self.range.0.saturating_add(slack);
        from.saturating_sub(reach) <= self.at.x && self.at.x <= from.saturating_add(reach)
    }

    /// `low ≤ y ≤ high` widened by the range height, the upper bound by one
    /// more unit for a 1x1 hitbox.
    fn reach_y(&self, low: i32, high: i32) -> bool {
        let h = self.range.1;
        low.saturating_sub(h) <= self.at.y
            && self.at.y
                <= high
                    .saturating_add(h)
                    .saturating_add(i32::from(self.full_hitbox))
    }

    /// the hero's own position `hero`: `|x − hero x| ≤ width`
    /// (one more for event touch, `wide`), `hero y − height − hero hitbox ≤
    /// y ≤ hero y + height + hitbox`.
    pub fn holds_hero(&self, hero: HalfPoint, hero_full_hitbox: bool, wide: bool) -> bool {
        self.reach_x(hero.x, i32::from(wide))
            && self.reach_y(hero.y.saturating_sub(i32::from(hero_full_hitbox)), hero.y)
    }

    /// The action-key check's first loop, the faced position `faced`: `|x − faced x|
    /// ≤ width + 1`, `faced y − height − (hero hitbox when facing left or
    /// right) ≤ y ≤ faced y + height + hitbox`.
    pub fn holds_faced(&self, faced: HalfPoint, hero_full_hitbox: bool, sideways: bool) -> bool {
        let low = faced
            .y
            .saturating_sub(i32::from(hero_full_hitbox && sideways));
        self.reach_x(faced.x, 1) && self.reach_y(low, faced.y)
    }

    /// The action-key check's second loop, past a counter at `point`: as
    /// [`Self::holds_faced`] without the hero's hitbox.
    pub fn holds_past_counter(&self, point: HalfPoint) -> bool {
        self.reach_x(point.x, 1) && self.reach_y(point.y, point.y)
    }

    /// the position `target` a refused step of the hero runs
    /// into: `|x − target x| ≤ width + 1`, `target y − height − hero
    /// hitbox ≤ y ≤ target y + height + hitbox`.
    pub fn holds_bump(&self, target: HalfPoint, hero_full_hitbox: bool) -> bool {
        self.reach_x(target.x, 1)
            && self.reach_y(
                target.y.saturating_sub(i32::from(hero_full_hitbox)),
                target.y,
            )
    }

    /// from the event's side: the hero at `hero` is within
    /// `|hero x − x| ≤ width + 1` and `y − height ≤ hero y ≤ y + height +
    /// hero hitbox` of the event's position (where it stands, or where a
    /// step it tries would take it).
    pub fn touches_hero(&self, hero: HalfPoint, hero_full_hitbox: bool) -> bool {
        let (w, h) = (self.range.0.saturating_add(1), self.range.1);
        self.at.x.saturating_sub(w) <= hero.x
            && hero.x <= self.at.x.saturating_add(w)
            && self.at.y.saturating_sub(h) <= hero.y
            && hero.y
                <= self
                    .at
                    .y
                    .saturating_add(h)
                    .saturating_add(i32::from(hero_full_hitbox))
    }
}

/// The position the action-key check tests in front of the hero at `hero`: one step
/// of `unit` toward `facing`, except that a hero with a 1x1 hitbox facing
/// up (7, 8, 9) always looks 2 units up. Not modelled: the
/// pixel offsets it adds for left / up facings.
pub fn faced(hero: HalfPoint, facing: Direction, unit: StepUnit, full_hitbox: bool) -> HalfPoint {
    let mut front = hero.toward_units(facing, unit.units());
    if full_hitbox && facing.to_delta().1 < 0 {
        front.y = hero.y.saturating_sub(UNITS_PER_TILE);
    }
    front
}

/// Whether `facing` is left or right (numpad 4 / 6): only then does the
/// hero's hitbox widen the faced check.
pub fn is_sideways(facing: Direction) -> bool {
    matches!(facing, Direction::Left | Direction::Right)
}

/// The position past a counter at `point`: 2 units further
/// toward `facing` on each axis it moves along.
pub fn past_counter(point: HalfPoint, facing: Direction) -> HalfPoint {
    let (dx, dy) = facing.to_delta();
    HalfPoint {
        x: point.x.saturating_add(dx.saturating_mul(UNITS_PER_TILE)),
        y: point.y.saturating_add(dy.saturating_mul(UNITS_PER_TILE)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_event;
    use pretty_assertions::assert_eq;

    fn body(x: i32, y: i32, options: u8, range: (u8, u8)) -> EventBody {
        let mut event = test_event(1, x, y, 0, Vec::new());
        let page = &mut event.pages[0];
        page.flags = options;
        page.contact_width = range.0;
        page.contact_height = range.1;
        EventBody::new(placed(x, y, Some(page)), page)
    }

    #[test]
    fn positions_are_half_tiles_and_pages_shift_them() {
        assert_eq!(HalfPoint::of_tile(30, 17), HalfPoint { x: 60, y: 34 });
        let up = body(18, 9, page_options::HALF_TILE_UP, (0, 0));
        assert_eq!(up.at, HalfPoint { x: 36, y: 17 });
        let left = body(18, 9, page_options::HALF_TILE_LEFT, (0, 0));
        assert_eq!(left.at, HalfPoint { x: 35, y: 18 });
        assert_eq!(HalfPoint { x: 35, y: 17 }.tile(), (17, 8));
    }

    #[test]
    fn own_tile_ranges_are_half_widths_and_event_touch_is_one_wider() {
        let hero = HalfPoint::of_tile(5, 5);
        // Width 3 reaches one tile either way (|2·dx| ≤ 3), 4 two tiles.
        assert!(body(6, 5, 0, (3, 0)).holds_hero(hero, false, false));
        assert!(!body(7, 5, 0, (3, 0)).holds_hero(hero, false, false));
        assert!(body(7, 5, 0, (4, 0)).holds_hero(hero, false, false));
        // Event touch adds one unit: width 3 now reaches two tiles.
        assert!(body(7, 5, 0, (3, 0)).holds_hero(hero, false, true));
        assert!(!body(6, 5, 0, (0, 0)).holds_hero(hero, false, true));
    }

    #[test]
    fn faced_and_counter_positions_are_whole_tiles_ahead() {
        let hero = HalfPoint::of_tile(30, 19);
        let front = faced(hero, Direction::Up, StepUnit::Whole, true);
        assert_eq!(front.tile(), (30, 18));
        assert_eq!(past_counter(front, Direction::Up).tile(), (30, 17));
        let innkeeper = body(30, 17, 0x23, (0, 0));
        assert!(!innkeeper.holds_faced(front, true, false));
        assert!(innkeeper.holds_past_counter(past_counter(front, Direction::Up)));
        let diagonal = faced(hero, Direction::UpRight, StepUnit::Whole, true);
        assert_eq!(diagonal.tile(), (31, 18));
    }

    #[test]
    fn half_tile_steps_face_one_unit_ahead_but_a_1x1_hero_looks_up_two() {
        // F = H + d·step; up with a 1x1 hitbox, −2.
        assert_eq!(StepUnit::from_settings_byte(0), StepUnit::Half);
        assert_eq!(StepUnit::from_settings_byte(1), StepUnit::Whole);
        assert_eq!(StepUnit::from_settings_byte(7), StepUnit::Half);
        let hero = HalfPoint { x: 61, y: 38 };
        let half = StepUnit::Half;
        assert_eq!(
            faced(hero, Direction::Left, half, true),
            HalfPoint { x: 60, y: 38 }
        );
        assert_eq!(
            faced(hero, Direction::Down, half, true),
            HalfPoint { x: 61, y: 39 }
        );
        assert_eq!(
            faced(hero, Direction::Up, half, false),
            HalfPoint { x: 61, y: 37 }
        );
        assert_eq!(
            faced(hero, Direction::Up, half, true),
            HalfPoint { x: 61, y: 36 }
        );
        assert_eq!(
            faced(hero, Direction::UpLeft, half, true),
            HalfPoint { x: 60, y: 36 }
        );
        // Past a counter stays 2 units further along the facing.
        let front = faced(hero, Direction::Up, half, true);
        assert_eq!(
            past_counter(front, Direction::Up),
            HalfPoint { x: 61, y: 34 }
        );
        // An event a tile below a half-step hero is only in reach once the
        // hero stands half a tile closer (no event hitbox).
        let below = body(30, 20, 0, (0, 0));
        let far = faced(HalfPoint { x: 60, y: 38 }, Direction::Down, half, true);
        assert!(!below.holds_faced(far, true, false));
        let near = faced(HalfPoint { x: 60, y: 39 }, Direction::Down, half, true);
        assert!(below.holds_faced(near, true, false));
    }

    #[test]
    fn events_touch_the_hero_from_where_they_stand_or_step() {
        let npc = body(4, 4, 0x23, (0, 0));
        assert!(npc.touches_hero(HalfPoint::of_tile(4, 4), true));
        assert!(!npc.touches_hero(HalfPoint::of_tile(4, 5), true));
        let step = npc.moved_to(HalfPoint::of_tile(4, 5));
        assert!(step.touches_hero(HalfPoint::of_tile(4, 5), true));
        // A range of 2 reaches the next tile.
        let ranged = body(4, 4, 0, (2, 2));
        assert!(ranged.touches_hero(HalfPoint::of_tile(5, 5), false));
        assert!(!ranged.touches_hero(HalfPoint::of_tile(6, 4), false));
    }
}
