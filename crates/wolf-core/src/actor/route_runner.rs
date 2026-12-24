//! The move route interpreter: forced and page routes, the route commands, and the
//! turns, jumps and facings they order.

use super::*;

impl EventActor {
    /// One frame of the forced route, if any; one that ends
    /// without "Repeat" gives the page's route back.
    pub(super) fn run_forced<C: CollisionWorld>(
        &mut self,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        let Some(mut forced) = self.forced.take() else {
            return;
        };
        let flags = forced.route.flags;
        // A route with no command is dropped at once,
        // "Repeat" or not.
        if forced.route.commands.is_empty() {
            return;
        }
        let end = self.follow(
            &forced.route.commands,
            flags,
            forced.common_event,
            &mut forced.index,
            context,
            host,
        );
        if !end || flags & ROUTE_REPEAT != 0 {
            self.forced = Some(forced);
        }
    }

    /// One frame of the page's custom route; it stays at its end once it
    /// ends without "Repeat".
    pub(super) fn run_page_route<C: CollisionWorld>(
        &mut self,
        page: &WolfEventPage,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) {
        if self.finished {
            return;
        }
        let mut index = self.route_index;
        if self.follow(
            &page.route,
            page.route_flags,
            None,
            &mut index,
            context,
            host,
        ) && page.route_flags & ROUTE_REPEAT == 0
        {
            self.finished = true;
        }
        self.route_index = index;
    }

    /// Runs `command`.
    // lint-complexity: allow(reason = "flat dispatch: one arm per move route command")
    #[allow(
        clippy::too_many_lines,
        reason = "a flat match over the route command table, one short arm per command, mirroring Game.exe's dispatch"
    )]
    pub(super) fn run<C: CollisionWorld>(
        &mut self,
        command: &RouteCommand,
        flags: u8,
        common_event: Option<u32>,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> Outcome {
        let arg = |i: usize| command.args.get(i).copied().unwrap_or(0);
        // An argument that is a value: a variable reference is read for the
        // common event that issued the route, at each try. The destination
        // operand of commands 28 / 55 stays `arg(0)`.
        let value = |host: &dyn RouteHost, i: usize| host.value_in(arg(i), common_event);
        let here = (self.body.tile_x, self.body.tile_y);
        let skip = flags & ROUTE_SKIP != 0;
        // The movement commands' end: done with "Skip", or
        // when a step or a jump got under way.
        let moved = |started: bool| {
            if started || skip {
                Outcome::Done
            } else {
                Outcome::Retry
            }
        };
        let done = |done: bool| if done { Outcome::Done } else { Outcome::Retry };
        match command.id {
            route::MOVE_FIRST..=route::MOVE_LAST => {
                let direction = route_direction(command.id, route::MOVE_FIRST);
                done(self.step(direction, flags, context))
            }
            route::FACE_FIRST..=route::FACE_LAST => {
                self.face(route_direction(command.id, route::FACE_FIRST));
                Outcome::Done
            }
            route::RANDOM_MOVE => {
                let started = self.random_step(context, host);
                moved(started)
            }
            route::MOVE_TOWARD_LEADER => {
                let started = self.step_toward_hero(context, host);
                // done once a step got under way, or with "Skip";
                // at the hero's position there is nothing to do.
                if self.position() == context.hero {
                    Outcome::Done
                } else {
                    moved(started)
                }
            }
            route::MOVE_AWAY_FROM_LEADER => {
                let Some(toward) = toward(here, context.leader) else {
                    return Outcome::Done;
                };
                done(self.step(toward.opposite(), flags, context))
            }
            route::STEP_FORWARD => done(self.step(self.body.facing, flags, context)),
            route::JUMP => {
                let (dx, dy) = (value(&*host, 0), value(&*host, 1));
                let step_units = self.body.step_units.unwrap_or(contact::STEP_UNITS);
                let units = (dx.wrapping_mul(step_units), dy.wrapping_mul(step_units));
                let at = self.body.position();
                let target = HalfPoint {
                    x: at.x.wrapping_add(units.0),
                    y: at.y.wrapping_add(units.1),
                };
                moved(self.jump(units, target, context))
            }
            route::JUMP_TO_POSITION => {
                let (x, y) = (value(&*host, 0), value(&*host, 1));
                let at = self.position();
                let units = (
                    x.wrapping_mul(UNITS_PER_TILE).wrapping_sub(at.x),
                    y.wrapping_mul(UNITS_PER_TILE).wrapping_sub(at.y),
                );
                moved(self.jump(units, HalfPoint::of_tile(x, y), context))
            }
            route::STEP_BACKWARD => {
                let facing = self.body.facing;
                let started = self.step(facing.opposite(), flags, context);
                self.body.facing = facing;
                done(started)
            }
            route::TURN_RIGHT | route::TURN_LEFT => {
                self.turn(command.id == route::TURN_RIGHT);
                Outcome::Done
            }
            route::RANDOM_TURN => {
                // bit 0 set turns left (23), else right (22).
                self.turn(host.random() & 1 == 0);
                Outcome::Done
            }
            route::RANDOM_FACE => {
                let facing = self.body.facing;
                let diagonal = context.settings.diagonal_sprites;
                if let Some(direction) =
                    random_facing(host.random(), context.settings.directions, facing, diagonal)
                {
                    self.face(direction);
                }
                Outcome::Done
            }
            route::FACE_TOWARD_LEADER => {
                self.face_toward(context.hero, context.settings.diagonal_sprites);
                Outcome::Done
            }
            route::FACE_AWAY_FROM_LEADER => {
                if let Some(direction) = toward(here, context.leader) {
                    self.face(direction.opposite());
                }
                Outcome::Done
            }
            route::SET_VARIABLE => {
                host.set_value(arg(0), value(&*host, 1));
                Outcome::Next
            }
            route::ADD_VARIABLE => {
                let sum = value(&*host, 1).wrapping_add(value(&*host, 0));
                host.set_value(arg(0), sum);
                Outcome::Next
            }
            route::SET_MOVE_SPEED => {
                self.move_speed = level(value(&*host, 0));
                Outcome::Next
            }
            route::SET_MOVE_FREQUENCY => {
                self.move_frequency = level(value(&*host, 0));
                Outcome::Next
            }
            route::SET_ANIMATION_FREQUENCY => {
                self.animation_frequency = level(value(&*host, 0));
                self.body.animation_frequency = self.animation_frequency;
                Outcome::Next
            }
            route::OPTION_FIRST..=route::OPTION_LAST => {
                let index = command.id.saturating_sub(route::OPTION_FIRST);
                // Five options, each set by an even command and cleared by the odd one after it.
                let option = [
                    page_options::IDLE_ANIMATION,
                    page_options::WALK_ANIMATION,
                    page_options::FIXED_DIRECTION,
                    page_options::PASS_THROUGH,
                    page_options::ABOVE_CHARACTERS,
                ]
                .get(usize::from(index / 2))
                .copied()
                .unwrap_or(0);
                if index.is_multiple_of(2) {
                    self.options |= option;
                } else {
                    // Only the bit goes: Game.exe's neutral reset for a character without
                    // "Idle Animation" is the standing update's (`update_body`), so a walk under way
                    // keeps its cycle when a route re-arms Option Off on every step.
                    self.options &= !option;
                }
                Outcome::Next
            }
            route::SET_SPRITE => {
                if let Some(file) = host.character_sprite(value(&*host, 0)) {
                    self.sprite = Some(file);
                }
                Outcome::Next
            }
            route::SET_OPACITY => {
                let opacity = value(&*host, 0).clamp(0, i32::from(u8::MAX));
                self.opacity = u8::try_from(opacity).unwrap_or(OPAQUE);
                Outcome::Next
            }
            route::PLAY_SOUND => {
                host.play_sound(value(&*host, 0));
                Outcome::Next
            }
            route::WAIT => {
                self.wait = u32::try_from(value(&*host, 0)).unwrap_or(0);
                Outcome::Next
            }
            route::HALF_TILE_STEPS => {
                self.step_units = 1;
                self.route_step_units = Some(1);
                self.body.step_units = Some(1);
                Outcome::Next
            }
            route::FULL_TILE_STEPS => {
                self.step_units = 2;
                self.route_step_units = Some(2);
                if self.body.step_units.is_some() {
                    self.body.step_units = Some(2);
                }
                Outcome::Next
            }
            route::PATTERN_1 | route::PATTERN_2 | route::PATTERN_3 => {
                self.pattern = command.id.saturating_sub(route::PATTERN_1);
                Outcome::Next
            }
            route::PATTERN_4 | route::PATTERN_5 => {
                self.pattern = command
                    .id
                    .saturating_sub(route::PATTERN_4)
                    .saturating_add(3);
                Outcome::Next
            }
            route::SET_HEIGHT => {
                self.height = value(&*host, 0);
                Outcome::Next
            }
            route::APPROACH_POSITION | route::APPROACH_EVENT => {
                // Compared in position units, not tiles: with half-tile
                // steps the tile changes a unit before its centre, and CE 40
                // reissues the step until the hero stands on the centre
                // (spec 12.3).
                let goal = if command.id == route::APPROACH_EVENT {
                    // No character to approach is no step (spec 17.1).
                    approach_event_goal(value(&*host, 0), context)
                } else {
                    Some(tile_units((value(&*host, 0), value(&*host, 1))))
                };
                match goal.and_then(|goal| self.approach(goal, context, host)) {
                    None => Outcome::Done,
                    // a step that took ends the command, and
                    // so does "Skip" (flags 2) whatever happened.
                    Some(took) => done(took || skip),
                }
            }
            route::AUTO_MOVE_STRICT
            | route::AUTO_MOVE_POSITION
            | route::AUTO_MOVE_LARGE
            | route::AUTO_MOVE_STRICT_ONCE
            | route::AUTO_MOVE_POSITION_ONCE
            | route::AUTO_MOVE_LARGE_ONCE => {
                let goal = (value(&*host, 0), value(&*host, 1));
                // 159..=161 are 59..=61 that drop their plan after the step.
                let (options, once) = match command.id {
                    route::AUTO_MOVE_STRICT => (0, false),
                    route::AUTO_MOVE_POSITION => (REPLAN, false),
                    route::AUTO_MOVE_LARGE => (REPLAN | LARGE_BUDGET, false),
                    route::AUTO_MOVE_STRICT_ONCE => (0, true),
                    route::AUTO_MOVE_POSITION_ONCE => (REPLAN, true),
                    _ => (REPLAN | LARGE_BUDGET, true),
                };
                self.auto_move(options, once, goal, skip, context, host)
            }
            // Commands the runner has no case for (42, 43, above 58) move on
            // in the same frame.
            _ => Outcome::Next,
        }
    }

    /// A 90-degree turn (route commands 22 / 23).
    pub(super) fn turn(&mut self, right: bool) {
        let (dx, dy) = self.body.facing.to_delta();
        // Screen y points down: a right turn maps (dx, dy) to (-dy, dx).
        #[allow(
            clippy::arithmetic_side_effects,
            reason = "a direction's delta is -1, 0 or 1, so negating it cannot overflow"
        )]
        let turned = if right {
            Direction::from_delta(-dy, dx)
        } else {
            Direction::from_delta(dy, -dx)
        };
        if let Some(direction) = turned {
            self.face(direction);
        }
    }

    /// A jump by `units` position units (Game.exe's jump for route
    /// command 21, whose steps are multiplied by [`Self::step_units`], and
    /// its jump to a position for 62, `2 * target - position`), landing on tile
    /// `landing`. A real jump turns toward its longer axis (vertical on
    /// ties) unless the direction is fixed, then lands only on a tile that
    /// takes it ([`CollisionWorld::can_land`]); otherwise it stays, turned.
    /// With pass-through on, any tile on the map takes it.
    /// A jump in place checks nothing. Landing moves at once and forgets
    /// the facing saved on start; the jump lasts
    /// `2 * ((isqrt(ux^2 + uy^2) - move speed + 15) / 2)` frames, with
    /// Game.exe's 32-bit arithmetic. True when it landed somewhere else or
    /// its frames are under way, which ends the command.
    pub(super) fn jump<C: CollisionWorld>(
        &mut self,
        (ux, uy): (i32, i32),
        target: HalfPoint,
        context: &RouteContext<'_, C>,
    ) -> bool {
        if ux != 0 || uy != 0 {
            let facing = if ux.unsigned_abs() > uy.unsigned_abs() {
                if ux < 0 {
                    Direction::Left
                } else {
                    Direction::Right
                }
            } else if uy < 0 {
                Direction::Up
            } else {
                Direction::Down
            };
            self.face(facing);
            let mover = LandMover {
                units: self.body.step_units.unwrap_or(contact::STEP_UNITS),
                full_hitbox: self.body.full_hitbox,
            };
            // A pass-through character is held by the map's edge only.
            let lands = if self.has_option(page_options::PASS_THROUGH) {
                let world = PassThrough {
                    world: context.world,
                };
                world.can_land_at(target, mover)
            } else {
                context.world.can_land_at(target, mover)
            };
            if !lands {
                return false;
            }
        }
        let from = self.body.position();
        let moved = target != from;
        // Half-tile offsets survive the landing (`warp` would snap to the tile).
        self.body.warp_to(target);
        self.saved_facing = None;
        self.idle_frames = 0;
        let squared = ux.wrapping_mul(ux).wrapping_add(uy.wrapping_mul(uy));
        // `cvttsd2si` of the square root: a wrapped negative sum is NaN,
        // which converts to `i32::MIN`.
        let distance = squared.checked_isqrt().unwrap_or(i32::MIN);
        let half = distance
            .wrapping_sub(i32::from(self.move_speed))
            .wrapping_add(JUMP_FRAMES_BASE)
            / 2;
        self.jump = u32::try_from(half.wrapping_mul(2)).unwrap_or(0);
        self.jump_half = u32::try_from(half).unwrap_or(0);
        self.body.leap = Some(Leap {
            back: (from.x.wrapping_sub(target.x), from.y.wrapping_sub(target.y)),
            left: self.jump,
            total: self.jump,
        });
        moved || self.jump > 0
    }

    /// Turns to `direction` unless the direction is fixed; a turn sets the
    /// move frequency timer back to 0 (route commands 8..=15).
    pub(super) fn face(&mut self, direction: Direction) {
        if !self.has_option(page_options::FIXED_DIRECTION) {
            self.body.facing = direction;
            self.idle_frames = 0;
        }
    }
}

/// The direction of the movement or turn command `id`, `first` being the first command of its
/// range of eight (the arm that calls this matches that range).
pub(super) fn route_direction(id: u8, first: u8) -> Direction {
    ROUTE_DIRECTIONS
        .get(usize::from(id.saturating_sub(first)))
        .copied()
        .unwrap_or_default()
}

/// A route setting value clamped to `0..=6`.
pub(super) fn level(value: i32) -> u8 {
    u8::try_from(value.clamp(0, 6)).unwrap_or(3)
}

/// The cardinal direction from `from` toward `to` along the longer axis
/// (vertical on ties); `None` when they are the same tile. Provisional:
/// the axis choice is not confirmed in Game.exe.
pub(super) fn toward(from: (i32, i32), to: (i32, i32)) -> Option<Direction> {
    let dx = gap(to.0, from.0);
    let dy = gap(to.1, from.1);
    if dx == 0 && dy == 0 {
        None
    } else if dx.abs() > dy.abs() {
        Some(if dx > 0 {
            Direction::Right
        } else {
            Direction::Left
        })
    } else {
        Some(if dy > 0 {
            Direction::Down
        } else {
            Direction::Up
        })
    }
}
