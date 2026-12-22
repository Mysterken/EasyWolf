//! An actor's own movement: the random and toward-the-hero move types, the follower's
//! follow, and the automatic move of a page without a custom route.

use super::*;

impl EventActor {
    /// Move type "Random": `random % 6` below 4 takes a
    /// random step (route command 16), 4 a step forward,
    /// 5 waits again (the timer back to 0). Steps that cannot
    /// be made do not turn the character, and the timer stays, so it tries
    /// again next frame.
    pub fn move_randomly<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        match host.random() % 6 {
            0..=3 => {
                self.random_step(context, host);
            }
            4 => {
                self.try_step(self.body.facing, false, context);
            }
            _ => self.idle_frames = 0,
        }
    }

    /// Move type "Toward Leader": within 20 half tiles of the
    /// hero (`|dx| + |dy|`), `random % 6` below 4 steps toward the hero
    /// (`Self::step_toward_hero`), 4 takes a random step, 5 a step
    /// forward; farther away, a random step. Not modelled: the shorter way
    /// round on looping maps.
    pub fn move_toward_hero<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        let here = self.position();
        let distance = gap(here.x, context.hero.x)
            .abs()
            .saturating_add(gap(here.y, context.hero.y).abs());
        if distance >= TOWARD_HERO_RANGE {
            self.random_step(context, host);
            return;
        }
        match host.random() % 6 {
            0..=3 => {
                self.step_toward_hero(context, host);
            }
            4 => {
                self.random_step(context, host);
            }
            _ => {
                self.try_step(self.body.facing, false, context);
            }
        }
    }

    /// Random Move: a step the setting's random direction
    /// picks ([`random_direction`]), not turning when it cannot be made.
    /// A diagonal one by a character with [`Self::diagonal_slide`] slides
    /// along an open axis when the diagonal is blocked. True when a step
    /// started.
    pub(super) fn random_step<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> bool {
        random_direction(host.random(), context.settings.directions).is_some_and(|direction| {
            match direction.components() {
                Some((side, vertical)) if self.diagonal_slide => {
                    self.step_diagonal(direction, (side, vertical), false, context)
                }
                _ => self.try_step(direction, false, context),
            }
        })
    }

    /// A step toward the hero (route command 17 and "Toward Leader"),
    /// from the offset `(dx, dy)` of the event's position less
    /// the hero's, in half tiles; none when they are the same. With eight
    /// directions: straight along the one axis that is off, else the
    /// diagonal toward the hero, sliding along one axis when it is
    /// blocked (`Self::step_diagonal`). With four: along the longer axis (a tie
    /// is broken by `random & 1`: 0 favours the horizontal), and if that
    /// step cannot be made, along the other axis when it is off. Each step
    /// turns first, even when it cannot be made. With eight directions the
    /// character gets [`Self::diagonal_slide`] and keeps it. True when a step
    /// started.
    pub(super) fn step_toward_hero<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> bool {
        let here = self.position();
        let dx = gap(here.x, context.hero.x);
        let dy = gap(here.y, context.hero.y);
        if dx == 0 && dy == 0 {
            return false;
        }
        // The event right of the hero (dx > 0) steps left, below it up.
        let horizontal = if dx < 1 {
            Direction::Right
        } else {
            Direction::Left
        };
        let vertical = if dy < 1 {
            Direction::Down
        } else {
            Direction::Up
        };
        match context.settings.directions {
            8 => {
                self.diagonal_slide = true;
                let direction = match (dx != 0, dy != 0) {
                    (false, _) => vertical,
                    (true, false) => horizontal,
                    (true, true) => match (dx < 1, dy < 1) {
                        (true, true) => Direction::DownRight,
                        (true, false) => Direction::UpRight,
                        (false, true) => Direction::DownLeft,
                        (false, false) => Direction::UpLeft,
                    },
                };
                match direction.components() {
                    Some(parts) => self.step_diagonal(direction, parts, true, context),
                    None => self.try_step(direction, true, context),
                }
            }
            4 => {
                let (mut ax, mut ay) = (dx.abs(), dy.abs());
                if ax == ay {
                    if host.random() & 1 == 0 {
                        ax = ax.saturating_add(1);
                    } else {
                        ay = ay.saturating_add(1);
                    }
                }
                let (first, second, second_off) = if ax > ay {
                    (horizontal, vertical, dy != 0)
                } else {
                    (vertical, horizontal, dx != 0)
                };
                self.try_step(first, true, context)
                    || (second_off && self.try_step(second, true, context))
            }
            _ => false,
        }
    }

    /// One frame of the route runner over `commands` from `index`: runs
    /// commands until one ends the frame. True when it reached the end of
    /// the list (`index` back to 0 with "Repeat"); a route ending this way
    /// spends the frame on it, and one ending without "Repeat"
    /// sets the move frequency timer back to 0.
    pub(super) fn follow<C: CollisionWorld>(
        &mut self,
        commands: &[RouteCommand],
        flags: u8,
        common_event: Option<u32>,
        index: &mut usize,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> bool {
        loop {
            let Some(command) = commands.get(*index) else {
                if flags & ROUTE_REPEAT != 0 {
                    *index = 0;
                } else {
                    self.idle_frames = 0;
                }
                return true;
            };
            let outcome = self.run(command, flags, common_event, context, host);
            if outcome != Outcome::Retry {
                *index = index.saturating_add(1);
            }
            if outcome != Outcome::Next || self.wait > 0 {
                return false;
            }
        }
    }

    /// Auto Move to `goal` (route commands 59..=61, spec 15):
    /// plans on the command's first try, then follows the plan a step a
    /// try ([`Plan::follow`]), each step made as route command 54 makes it
    /// ([`Self::approach`]). The command ends when the plan is spent. A
    /// goal with no path, or a step that did not take, ends it only under
    /// "Skip"; otherwise the next try plans again or steps again.
    ///
    /// `once` is commands 159..=161 (spec 17.2): the plan is dropped right
    /// after the step, which ends the command like route command 54's
    /// does, so the next run plans again.
    pub(super) fn auto_move<C: CollisionWorld>(
        &mut self,
        options: u8,
        once: bool,
        goal: (i32, i32),
        skip: bool,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> Outcome {
        let tiles = context.map.unit_tiles();
        let at = self.position();
        let mover = Mover {
            id: self
                .event_id
                .map_or(find_path::HERO, |id| i32::try_from(id).unwrap_or(-1)),
            position: (at.x, at.y),
            heading: self.last_direction.unwrap_or(self.body.facing).to_delta(),
            full_hitbox: self.body.full_hitbox,
            eight_directions: context.settings.directions == 8,
            loops: if context.compat.find_path_defaults_to_map_loop {
                context.map_loop
            } else {
                (false, false)
            },
            tiles: &tiles,
            entities: context.entities,
        };
        let planning = self.plan.is_none();
        if planning {
            match Plan::start(&mover, goal, options) {
                Some(plan) => self.plan = Some(plan),
                None => return if skip { Outcome::Done } else { Outcome::Retry },
            }
        }
        let Some(next) = self.plan.as_mut().map(|plan| plan.follow(&mover, planning)) else {
            return Outcome::Retry;
        };
        match next {
            Next::Step(tile) => {
                // a step that did not move the character
                // drops the command under "Skip".
                let took = self.approach(tile_units(tile), context, host) == Some(true);
                if once {
                    self.plan = None;
                    if took || skip {
                        Outcome::Done
                    } else {
                        Outcome::Retry
                    }
                } else if took {
                    Outcome::Retry
                } else if skip {
                    self.plan = None;
                    Outcome::Done
                } else {
                    Outcome::Retry
                }
            }
            Next::Arrive(tile) => {
                self.plan = None;
                let _ = self.approach(tile_units(tile), context, host);
                Outcome::Done
            }
            Next::Turn(direction) => {
                self.plan = None;
                self.face(direction);
                Outcome::Done
            }
        }
    }
}

/// Route command 53's goal in position units (mode 1, spec
/// 17.1, 22): the position of the map event `id`, of the hero for `-2`
/// (the leader's) or of the party follower `-3 - id` for `-3` and below,
/// each axis one unit on when the character's pixel fraction is a quarter
/// of the tile size or more (both axes read the x fraction).
/// `None` for a map with no events (tested before the id, so for the hero
/// too), `-1`, a follower the party does not have and an event the map does
/// not have, which end the command like a step that is not needed.
pub(super) fn approach_event_goal<C>(id: i32, context: &RouteContext<'_, C>) -> Option<(i32, i32)> {
    if !context.entities.iter().any(|entity| entity.id >= 0) {
        return None;
    }
    let (x, y, fraction) = match id {
        find_path::HERO => {
            let fraction = context
                .entities
                .iter()
                .find(|entity| entity.id == find_path::HERO)
                .map_or(0, |entity| entity.fraction);
            (context.hero.x, context.hero.y, fraction)
        }
        0.. => {
            let event = context.entities.iter().find(|entity| entity.id == id)?;
            (event.half.0, event.half.1, event.fraction)
        }
        ..=-3 => {
            #[allow(
                clippy::arithmetic_side_effects,
                reason = "`id` is at most -3 in this arm, so `-3 - id` is between 0 and `i32::MAX - 2`"
            )]
            let index = usize::try_from(-3 - id).ok()?;
            let follower = context.followers.get(index)?;
            let at = follower.target_position();
            (at.x, at.y, follower_fraction(follower, context.tile_size))
        }
        _ => return None,
    };
    let threshold = context.tile_size / FRACTION_ROUNDS_UP_DIVISOR;
    let round = i32::from(fraction >= threshold);
    Some((x.wrapping_add(round), y.wrapping_add(round)))
}

/// The pixels a follower is past its position: how far its step under way
/// has come over one position unit, 0 at rest.
pub(super) fn follower_fraction(follower: &Follower, tile_size: i32) -> i32 {
    if !follower.is_moving {
        return 0;
    }
    i32::from(follower.step_progress)
        .wrapping_mul(tile_size / UNITS_PER_TILE)
        .checked_div(i32::from(follower.step_duration.max(1)))
        .unwrap_or(0)
}

/// Random Move's direction from the raw value `roll`: with
/// eight directions `roll & 7` picks one of the eight move commands' (down,
/// left, right, up, then the diagonals), with four `roll & 3` one of the
/// first four; with any other setting none.
pub(super) fn random_direction(roll: u32, directions: u8) -> Option<Direction> {
    let mask = match directions {
        8 => 7,
        4 => 3,
        _ => return None,
    };
    ROUTE_DIRECTIONS
        .get(usize::try_from(roll & mask).ok()?)
        .copied()
}

/// Random Face's facing from the raw value `roll`, for a
/// character facing `facing`: `roll & 7` (eight directions) or `roll & 3`
/// (four) picks up, right, left, down, then (eight only) down-left,
/// down-right, up-left, up-right; without diagonal sprites those fall back
/// to a straight facing as [`EventActor::face_toward`] does. Any other
/// setting: none.
pub(super) fn random_facing(
    roll: u32,
    directions: u8,
    facing: Direction,
    diagonal: bool,
) -> Option<Direction> {
    const STRAIGHT: [Direction; 4] = [
        Direction::Up,
        Direction::Right,
        Direction::Left,
        Direction::Down,
    ];
    let pick = match directions {
        8 => roll & 7,
        4 => roll & 3,
        _ => return None,
    };
    let fallback = |diagonal_facing, side: Direction, vertical| {
        if diagonal {
            diagonal_facing
        } else if facing == side.opposite() {
            side
        } else {
            vertical
        }
    };
    Some(match pick {
        4 => fallback(Direction::DownLeft, Direction::Left, Direction::Down),
        5 => fallback(Direction::DownRight, Direction::Right, Direction::Down),
        6 => fallback(Direction::UpLeft, Direction::Left, Direction::Up),
        7 => fallback(Direction::UpRight, Direction::Right, Direction::Up),
        n => *STRAIGHT.get(usize::try_from(n).ok()?)?,
    })
}
