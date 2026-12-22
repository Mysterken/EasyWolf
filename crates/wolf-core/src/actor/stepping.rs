//! One step: the passability test, the diagonal step, the approach to a goal and the
//! step timing.

use super::*;

impl EventActor {
    /// A one-tile move command: turns and steps. Done when the step started,
    /// or when it cannot and "Skip" is on; otherwise it is retried. A
    /// diagonal one by a character with [`Self::diagonal_slide`] (the hero,
    /// and an event that has stepped toward a goal in eight directions)
    /// slides along an open axis when the diagonal is blocked
    /// ([`Self::step_diagonal`], spec 2c).
    pub(super) fn step<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        flags: u8,
        context: &RouteContext<'_, C>,
    ) -> bool {
        let started = match direction.components() {
            Some(parts) if self.diagonal_slide => {
                self.step_diagonal(direction, parts, true, context)
            }
            _ => self.try_step(direction, true, context),
        };
        started || flags & ROUTE_SKIP != 0
    }

    /// A step toward `direction` (Game.exe's step functions): with
    /// `turn_first` (their argument 1, the move
    /// commands) the character turns before the test, so it turns even when
    /// the step cannot be made; without (random moves and steps forward) it
    /// turns only with the step. A step that starts resets the move
    /// frequency timer. A refused `turn_first` step still turns the
    /// character toward it and keeps its walk cycle going, so it walks in
    /// place against the obstacle; the cycle runs on in the frame's
    /// animation update, once (Game.exe leaves the accumulator alone, and
    /// the timer keeps counting). A refused step without `turn_first`
    /// changes nothing. True when it started.
    pub(super) fn try_step<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        turn_first: bool,
        context: &RouteContext<'_, C>,
    ) -> bool {
        // Resolved once, from the facing before the step: with 4-direction sheets a diagonal
        // step never faces a diagonal.
        let facing =
            direction.resolve_step_facing(self.body.facing, context.settings.diagonal_sprites);
        if turn_first {
            self.face(facing);
        }
        let duration = self.step_ticks();
        // A pass-through character is held by the map's edge only.
        let started = if self.has_option(page_options::PASS_THROUGH) {
            let world = PassThrough {
                world: context.world,
            };
            self.body.begin_step(direction, duration, &world)
        } else {
            self.body.begin_step(direction, duration, context.world)
        };
        if started {
            self.face(facing);
            self.idle_frames = 0;
        } else if turn_first {
            self.face(facing);
            self.pushing = true;
        }
        self.record_step(direction, started);
        started
    }

    /// Notes the step toward `direction` that was tried, for the touch
    /// check, and its direction when it started.
    pub(super) fn record_step(&mut self, direction: Direction, started: bool) {
        let units = self.body.step_units.unwrap_or(contact::STEP_UNITS);
        self.attempt = Some(StepAttempt {
            target: self.shifted_point(self.body.position().toward_units(direction, units)),
            refused: !started,
        });
        if started {
            self.last_direction = Some(direction);
        }
    }

    /// Whether the step toward `direction` from the position `at` is open
    /// to this character (`CanMove`).
    pub(super) fn can_step_from<C: CollisionWorld>(
        &self,
        at: HalfPoint,
        direction: Direction,
        context: &RouteContext<'_, C>,
    ) -> bool {
        if self.has_option(page_options::PASS_THROUGH) {
            let world = PassThrough {
                world: context.world,
            };
            self.body.step_open_from(at, direction, &world)
        } else {
            self.body.step_open_from(at, direction, context.world)
        }
    }

    /// Route commands 53 and 54 (spec 12.3 and 17.1): one step
    /// toward `goal`, in position units, by the setting "Character
    /// Movement Direction". `None` when the character is on the goal;
    /// otherwise whether the step took (the setting being neither 4 nor 8,
    /// it never does).
    pub(super) fn approach<C: CollisionWorld>(
        &mut self,
        goal: (i32, i32),
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> Option<bool> {
        let at = self.position();
        let (width, height) = (context.map.map.width, context.map.map.height);
        let dx = wrapped_difference(at.x, goal.0, context.map_loop.0, width);
        let dy = wrapped_difference(at.y, goal.1, context.map_loop.1, height);
        if dx == 0 && dy == 0 {
            return None;
        }
        Some(match context.settings.directions {
            8 => self.approach_eight(dx, dy, context),
            4 => self.approach_four(dx, dy, context, host),
            _ => false,
        })
    }

    /// An eight-direction approach step for the difference `(dx, dy)` (here less goal).
    /// It gives the character [`Self::diagonal_slide`].
    fn approach_eight<C: CollisionWorld>(
        &mut self,
        dx: i32,
        dy: i32,
        context: &RouteContext<'_, C>,
    ) -> bool {
        self.diagonal_slide = true;
        let direction = match (dx.signum(), dy.signum()) {
            (-1, 1) => Direction::UpRight,
            (-1, -1) => Direction::DownRight,
            (1, 1) => Direction::UpLeft,
            (1, -1) => Direction::DownLeft,
            (-1, _) => Direction::Right,
            (1, _) => Direction::Left,
            (_, -1) => Direction::Down,
            _ => Direction::Up,
        };
        match direction.components() {
            Some(parts) => self.step_diagonal(direction, parts, true, context),
            None => self.try_step(direction, true, context),
        }
    }

    /// A four-direction approach step for the difference `(dx, dy)`: the longer axis first,
    /// a tie by the roll's parity; the other axis when that step cannot be made.
    fn approach_four<C: CollisionWorld>(
        &mut self,
        dx: i32,
        dy: i32,
        context: &RouteContext<'_, C>,
        host: &mut impl RouteHost,
    ) -> bool {
        let (mut along_x, mut along_y) = (dx.unsigned_abs(), dy.unsigned_abs());
        if along_x == along_y {
            if host.random() & 1 == 0 {
                along_x = along_x.saturating_add(1);
            } else {
                along_y = along_y.saturating_add(1);
            }
        }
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
        let (first, second, second_off) = if along_x <= along_y {
            (vertical, horizontal, dx != 0)
        } else {
            (horizontal, vertical, dy != 0)
        };
        self.try_step(first, true, context) || (second_off && self.try_step(second, true, context))
    }

    /// A diagonal step of the approach
    /// (spec 12.4) toward `direction`, made of `(side, vertical)`:
    /// taken when the four cardinal steps around it are open;
    /// otherwise the character slides along one axis, the vertical one
    /// unless that was its last step. Without `turn_first` it turns only
    /// with a step ([`Self::try_step`]). True when a step started.
    pub(super) fn step_diagonal<C: CollisionWorld>(
        &mut self,
        direction: Direction,
        (side, vertical): (Direction, Direction),
        turn_first: bool,
        context: &RouteContext<'_, C>,
    ) -> bool {
        // The turn comes first, as a cardinal step's does: with diagonal
        // sprites the diagonal, else the vertical part, or the side when
        // the character faces the opposite one.
        let facing = if context.settings.diagonal_sprites {
            direction
        } else if self.body.facing == side.opposite() {
            side
        } else {
            vertical
        };
        if turn_first {
            self.face(facing);
        }
        let units = self.body.step_units.unwrap_or(contact::STEP_UNITS);
        let at = self.body.position();
        let toward = |from: HalfPoint, direction: Direction| from.toward_units(direction, units);
        let open = |from, direction| self.can_step_from(from, direction, context);
        let clear = open(at, vertical)
            && open(toward(at, vertical), side)
            && open(at, side)
            && open(toward(at, side), vertical);
        if clear {
            let started = self
                .body
                .begin_step_to(toward(at, direction), self.step_ticks());
            // A turn resets the timer too, but a fixed direction makes none.
            if started {
                self.face(facing);
                self.idle_frames = 0;
            }
            self.record_step(direction, started);
            return started;
        }
        let slide = if self.last_direction != Some(vertical) && open(at, vertical) {
            Some(vertical)
        } else if open(at, side) {
            Some(side)
        } else if open(at, vertical) {
            Some(vertical)
        } else {
            None
        };
        match slide {
            Some(axis) => self.try_step(axis, turn_first, context),
            None => {
                self.record_step(direction, false);
                false
            }
        }
    }

    /// Ticks a whole-tile step takes at the character's move speed.
    pub(super) fn step_ticks(&self) -> u8 {
        self.body.step_ticks_at(self.move_speed)
    }
}

/// The position of tile `tile`, in position units.
pub(super) fn tile_units((x, y): (i32, i32)) -> (i32, i32) {
    (
        x.wrapping_mul(UNITS_PER_TILE),
        y.wrapping_mul(UNITS_PER_TILE),
    )
}

/// `here - goal` along one axis, in position units; on a looping axis of `tiles` tiles the
/// shortest of the three ways (straight, or across either edge).
fn wrapped_difference(here: i32, goal: i32, looping: bool, tiles: u32) -> i32 {
    let delta = here.wrapping_sub(goal);
    if !looping {
        return delta;
    }
    let size = i32::try_from(tiles).unwrap_or(i32::MAX).wrapping_mul(2);
    let candidates = [
        here.wrapping_sub(size).wrapping_sub(goal),
        here.wrapping_add(size).wrapping_sub(goal),
    ];
    let mut best = delta;
    for candidate in candidates {
        if candidate.unsigned_abs() < best.unsigned_abs() {
            best = candidate;
        }
    }
    best
}
