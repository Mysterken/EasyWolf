//! An actor's body: its page graphic, placement, position and shift, facing, and the
//! walking, pushing and idle animations.

use super::*;

impl EventActor {
    /// Switches to page `index` (`page` being that page): a new page brings
    /// its facing, options, speeds, opacity, pattern and sprite, resets the
    /// step units, and restarts its route. A new facing
    /// forgets the facing saved at the event's start. A shown page also
    /// brings its half-tile shift ([`Self::place`]): an event that had no page
    /// when the map loaded stands half a tile up / left once its page shows,
    /// as if the page had been there at the load. The body is not moved, so
    /// [`Self::position`] follows the shift, except for an event command 130
    /// moved, which keeps the position it was moved to. The same page again
    /// changes nothing.
    pub fn show_page(&mut self, index: Option<usize>, page: Option<&WolfEventPage>) {
        if index == self.page {
            return;
        }
        self.page = index;
        self.reset_idle_animation();
        self.route_index = 0;
        self.wait = 0;
        self.finished = false;
        self.plan = None;
        if let Some(page) = page {
            self.refresh_shift(page);
            self.shadow = page.shadow_graphic;
            let facing = Direction::from_numpad(page.direction).unwrap_or(Direction::Down);
            if facing != self.body.facing {
                self.body.facing = facing;
                self.saved_facing = None;
            }
            self.options = page.flags;
            self.animation_frequency = page.animation_frequency();
            self.body.animation_frequency = self.animation_frequency;
            self.move_speed = page.move_speed();
            self.move_frequency = page.move_frequency();
            self.opacity = page.opacity;
            self.pattern = page.frame;
            self.step_units = DEFAULT_STEP_UNITS;
            self.route_step_units = None;
            self.sprite = None;
        } else {
            self.shadow = 0;
            self.sprite = None;
        }
    }

    /// Step units to apply to [`Self::body`] for `step_unit`: in
    /// [`StepUnit::Half`] always `Some(self.step_units)`; in [`StepUnit::Whole`]
    /// `Some(1)` while route command 48 ("Half-Tile Steps") is active, else `None`.
    pub fn effective_step_units(&self, step_unit: StepUnit) -> Option<i32> {
        match step_unit {
            StepUnit::Half => Some(self.step_units),
            StepUnit::Whole => (self.route_step_units == Some(1)).then_some(1),
        }
    }

    /// Returns whether any bit of the `option` mask is set in the character's option bits.
    pub fn has_option(&self, option: u8) -> bool {
        self.options & option != 0
    }

    /// The sheet drawn for `page`: route command 44's, else the page's;
    /// `""` for a page drawn as a base tile (its tile id wins over the sheet
    /// name the editor writes beside it).
    pub fn sprite_name<'p>(&'p self, page: &'p WolfEventPage) -> &'p str {
        if let Some(sprite) = self.sprite.as_deref() {
            sprite
        } else if page.graphic_tile_id >= 0 {
            ""
        } else {
            page.graphic_name.as_str()
        }
    }

    /// Places the event half a tile up / left as `page` asks. The map load
    /// does it for the page shown then; [`Self::show_page`] does it again
    /// for a page shown later. Game.exe's exact rule for the later pages is
    /// not confirmed: this follows what the v200 captures show (a page with
    /// "Half-Tile Up" shown after the load is drawn half a tile up).
    pub fn place(&mut self, page: Option<&WolfEventPage>) {
        let at = contact::placed(0, 0, page);
        self.shift = (at.x.wrapping_neg(), at.y.wrapping_neg());
        self.shadow = page.map_or(0, |p| p.shadow_graphic);
    }

    /// Takes the shift of `page`, a page shown after the load. An event
    /// command 130 moved keeps its position: its body moves with the shift
    /// change. Which of the two Game.exe does for a moved event is not
    /// confirmed.
    pub(super) fn refresh_shift(&mut self, page: &WolfEventPage) {
        let before = self.shift;
        self.place(Some(page));
        if self.moved {
            let (dx, dy) = (
                self.shift.0.wrapping_sub(before.0),
                self.shift.1.wrapping_sub(before.1),
            );
            self.translate_body(dx, dy);
        }
    }

    /// Moves the body, and the step it is on, by `(dx, dy)` half-tile units.
    pub(super) fn translate_body(&mut self, dx: i32, dy: i32) {
        let body = &mut self.body;
        let split = |at: HalfPoint| {
            (
                (
                    at.x.div_euclid(contact::UNITS_PER_TILE),
                    at.y.div_euclid(contact::UNITS_PER_TILE),
                ),
                (
                    at.x.rem_euclid(contact::UNITS_PER_TILE),
                    at.y.rem_euclid(contact::UNITS_PER_TILE),
                ),
            )
        };
        let moved = |at: HalfPoint| HalfPoint {
            x: at.x.saturating_add(dx),
            y: at.y.saturating_add(dy),
        };
        ((body.tile_x, body.tile_y), body.half) = split(moved(body.position()));
        ((body.target_x, body.target_y), body.target_half) = split(moved(body.target_position()));
    }

    /// Puts the event back where a Game.exe save had it: at rest at
    /// `position` (as [`Self::position`] reports it, so the half-tile shift
    /// is added back), facing `facing` when the save holds one, drawing
    /// `sprite` in place of its page's sheet.
    pub fn restore(
        &mut self,
        position: HalfPoint,
        facing: Option<Direction>,
        sprite: Option<String>,
    ) {
        self.body.warp_to(HalfPoint {
            x: position.x.saturating_add(self.shift.0),
            y: position.y.saturating_add(self.shift.1),
        });
        if let Some(facing) = facing {
            self.body.facing = facing;
            self.saved_facing = None;
        }
        self.sprite = sprite;
    }

    /// Puts the event at rest at `at`, in half tiles, as command 130 does.
    /// The page's half-tile shift is added back to the body, so
    /// [`Self::position`] and [`Self::render_position`] land exactly on `at`
    /// whatever the page's half-tile options are, and a page shown later keeps
    /// that position ([`Self::show_page`]). The facing and the walk animation
    /// are left as they were (unlike [`Player::warp_to`], which restarts the
    /// cycle).
    pub fn move_to(&mut self, at: HalfPoint) {
        let at = HalfPoint {
            x: at.x.saturating_add(self.shift.0),
            y: at.y.saturating_add(self.shift.1),
        };
        let body = &mut self.body;
        let (tile_x, tile_y) = (
            at.x.div_euclid(contact::UNITS_PER_TILE),
            at.y.div_euclid(contact::UNITS_PER_TILE),
        );
        let half = (
            at.x.rem_euclid(contact::UNITS_PER_TILE),
            at.y.rem_euclid(contact::UNITS_PER_TILE),
        );
        (body.tile_x, body.tile_y) = (tile_x, tile_y);
        (body.target_x, body.target_y) = (tile_x, tile_y);
        body.half = half;
        body.target_half = half;
        body.is_moving = false;
        body.step_progress = 0;
        body.leap = None;
        self.moved = true;
    }

    /// Slides the event to `to` (half tiles, as [`Self::position`] reports
    /// it, so the page's half-tile shift is added back), as a write to its
    /// position character variables does: the drawn position moves toward the
    /// new target at the move speed ([`Player::slide_to`]). The event counts as
    /// moved, so a later page keeps the position.
    pub fn slide_to(&mut self, to: HalfPoint) {
        self.body.slide_to(HalfPoint {
            x: to.x.saturating_add(self.shift.0),
            y: to.y.saturating_add(self.shift.1),
        });
        self.moved = true;
    }

    /// The index of the page route command to run next.
    pub fn route_index(&self) -> usize {
        self.route_index
    }

    /// Resumes the page route at command `index`, as a save held the pointer.
    pub fn restore_route_index(&mut self, index: usize) {
        self.route_index = index;
    }

    /// Where Game.exe has the event, in half tiles: its tile, or the tile
    /// it is stepping to (a step moves the position at once and the drawing
    /// follows), less its half-tile shift.
    pub fn position(&self) -> HalfPoint {
        let at = if self.body.is_moving {
            self.body.target_position()
        } else {
            self.body.position()
        };
        self.shifted_point(at)
    }

    /// Where the event is drawn, in pixels for tiles of `tile_size` pixels:
    /// the body's interpolated position ([`Player::render_position`]) less
    /// the half-tile shift, which Game.exe applies to the drawing as it does
    /// to [`Self::position`].
    #[allow(
        clippy::as_conversions,
        reason = "the shift is 0 or 1 half tile and `UNITS_PER_TILE` is 2, so the i32 to f32 conversions are exact"
    )]
    pub fn render_position(&self, tile_size: f32) -> (f32, f32) {
        let (x, y) = self.body.render_position(tile_size);
        let unit = tile_size / contact::UNITS_PER_TILE as f32;
        (
            x - self.shift.0 as f32 * unit,
            y - self.shift.1 as f32 * unit,
        )
    }

    /// Tile `(x, y)` in half tiles, less the event's half-tile shift.
    pub fn shifted(&self, x: i32, y: i32) -> HalfPoint {
        self.shifted_point(HalfPoint::of_tile(x, y))
    }

    /// The body's position `at`, less the event's half-tile shift.
    pub(crate) fn shifted_point(&self, at: HalfPoint) -> HalfPoint {
        HalfPoint {
            x: at.x.saturating_sub(self.shift.0),
            y: at.y.saturating_sub(self.shift.1),
        }
    }

    /// Pixels the character is drawn above its position, for tiles of
    /// `tile_size` pixels (Game.exe's sprite Y): the
    /// jump's arc, `3 * (half^2 - (left - half)^2) / (160 / tile_size)`
    /// with `half` the jump's half and `left` its frames left, 10 pixels at the top of a 12-frame jump with 16-pixel
    /// tiles; plus the height off the ground (route command 58).
    /// Its shadow stays on the ground. In 32-bit arithmetic,
    /// as Game.exe's; a tile size over 160 lifts by the height alone.
    pub fn lift(&self, tile_size: i32) -> i32 {
        let left = i32::try_from(self.jump).unwrap_or(i32::MAX);
        let half = i32::try_from(self.jump_half).unwrap_or(i32::MAX);
        let diff = left.wrapping_sub(half);
        let delta = half
            .wrapping_mul(half)
            .wrapping_sub(diff.wrapping_mul(diff));
        let divisor = 160_i32.checked_div(tile_size.max(0)).unwrap_or(0);
        let arc = delta.wrapping_mul(3).checked_div(divisor).unwrap_or(0);
        arc.wrapping_add(self.height)
    }

    /// Whether a jump is under way (as in the original): the trigger
    /// checks pass over the event meanwhile.
    pub fn is_jumping(&self) -> bool {
        self.jump > 0
    }

    /// The step a route command tried since the last call, if any.
    pub fn take_step_attempt(&mut self) -> Option<StepAttempt> {
        self.attempt.take()
    }

    /// Whether the actor shows a graphic for `page`: a tile chip or a sheet
    /// (the page's, or route command 44's).
    pub fn shows_graphic(&self, page: &WolfEventPage) -> bool {
        page.graphic_tile_id >= 0 || !self.sprite_name(page).is_empty()
    }

    /// Whether the player and other events cannot walk through the actor
    /// shown as `page`: it shows a graphic (a tile chip, or a sheet the page
    /// or route command 44 names) and is not pass-through.
    pub fn is_solid(&self, page: &WolfEventPage) -> bool {
        self.shows_graphic(page) && !self.has_option(page_options::PASS_THROUGH)
    }

    /// The tile other characters find the actor on: its tile, or the tile it
    /// is stepping to. A step moves the actor at once and the drawing follows,
    /// so the tile it leaves is free from the step's start.
    pub fn occupied_tile(&self) -> (i32, i32) {
        if self.body.is_moving {
            (self.body.target_x, self.body.target_y)
        } else {
            (self.body.tile_x, self.body.tile_y)
        }
    }

    /// The animation's progress: the accumulator and the step
    /// of the cycle, which walking and idling share.
    pub fn idle_progress(&self) -> (f64, u8) {
        (self.body.accumulator, self.body.cycle_index)
    }

    /// The sheet column to draw on tick `tick`: the walk cycle while
    /// stepping (or in the walking pose, command 290 type 8) with "Walk
    /// Animation", the idle cycle while standing with "Idle Animation", else
    /// [`Self::pattern`].
    pub fn sheet_column(&self) -> usize {
        if self.body.is_moving || self.body.walking_pose {
            if self.has_option(page_options::WALK_ANIMATION) {
                return self.body.animation_column();
            }
        } else if self.has_option(page_options::IDLE_ANIMATION) {
            let pattern_count = self.body.pattern_count;
            return idle_pattern(
                pattern_count,
                neutral_column(pattern_count),
                self.body.cycle_index,
            );
        }
        usize::from(self.pattern)
    }

    /// Turns toward the hero at `hero` as Game.exe does (route
    /// command 26, and an event starting as the main event). The offset is
    /// the event's position less the hero's, in half tiles. None: no turn.
    /// Both axes off and neither more than three times the other: a
    /// diagonal facing with diagonal sprites; without, the vertical one
    /// unless the character faces sideways toward that side already, then
    /// the horizontal one. Otherwise the longer axis (vertical on ties).
    /// A fixed direction never turns. Not modelled: the hero's diagonal
    /// pixel offsets and looping maps.
    pub fn face_toward(&mut self, hero: HalfPoint, diagonal_sprites: bool) {
        let here = self.position();
        let dx = gap(here.x, hero.x);
        let dy = gap(here.y, hero.y);
        if (dx == 0 && dy == 0) || self.has_option(page_options::FIXED_DIRECTION) {
            return;
        }
        let (ax, ay) = (dx.abs(), dy.abs());
        let facing = self.body.facing;
        self.body.facing =
            if ax > 0 && ay > 0 && ax.saturating_mul(3) >= ay && ay.saturating_mul(3) >= ax {
                // The hero is left of the event (dx > 0) or right of it, and
                // above it (dy > 0) or below.
                let (side, diagonal) = match (dx > 0, dy > 0) {
                    (true, true) => (Direction::Left, Direction::UpLeft),
                    (true, false) => (Direction::Left, Direction::DownLeft),
                    (false, true) => (Direction::Right, Direction::UpRight),
                    (false, false) => (Direction::Right, Direction::DownRight),
                };
                let vertical = if dy > 0 {
                    Direction::Up
                } else {
                    Direction::Down
                };
                if diagonal_sprites {
                    diagonal
                } else if facing == side.opposite() {
                    side
                } else {
                    vertical
                }
            } else if ax > ay {
                if dx > 0 {
                    Direction::Left
                } else {
                    Direction::Right
                }
            } else if dy > 0 {
                Direction::Up
            } else {
                Direction::Down
            };
    }

    /// The event starts as the main event (any trigger but
    /// autorun): unless already turned, it saves its facing and
    /// turns toward the hero ([`Self::face_toward`]).
    pub fn turn_on_start(&mut self, hero: HalfPoint, diagonal_sprites: bool) {
        if self.turned_on_start {
            return;
        }
        self.saved_facing = Some(self.body.facing);
        self.face_toward(hero, diagonal_sprites);
        self.turned_on_start = true;
    }

    /// The main event that started this event ended: if it
    /// turned on start, the saved facing comes back, unless the direction
    /// is fixed or the facing was forgotten meanwhile.
    pub fn restore_facing(&mut self) {
        if !std::mem::take(&mut self.turned_on_start) {
            return;
        }
        if !self.has_option(page_options::FIXED_DIRECTION)
            && let Some(facing) = self.saved_facing
        {
            self.body.facing = facing;
        }
    }

    /// Counts a jump down by `step` frames, and the drawing along with it.
    pub(super) fn count_jump(&mut self, step: u32) {
        self.jump = self.jump.saturating_sub(step);
        if let Some(leap) = &mut self.body.leap {
            leap.left = self.jump;
        }
    }

    /// The movement part of the character step: a jump counts down, a
    /// step moves on, and the move frequency timer counts up at
    /// rest and on the frame a step arrives and is
    /// 0 between tiles.
    pub(super) fn update_body(&mut self, step: u32) {
        let idle = i32::try_from(step).unwrap_or(i32::MAX);
        let pushing = std::mem::take(&mut self.pushing);
        if self.jump > 0 {
            self.count_jump(step);
        } else if self.body.is_moving {
            if self.body.advance_step_by(step) {
                self.idle_frames = self.idle_frames.saturating_add(idle);
            } else {
                self.idle_frames = 0;
            }
        } else {
            self.idle_frames = self.idle_frames.saturating_add(idle);
            if pushing {
                self.update_pushing_animation(step);
                return;
            }
            // The walk cycle runs on across the steps of a route and is
            // back at neutral once the character has rested.
            if !self.has_option(page_options::IDLE_ANIMATION) && self.idle_frames > 1 {
                self.body.reset_animation();
            }
            self.update_idle_animation(step);
        }
    }

    /// The walk cycle of a character that tried to step into an obstacle
    /// last frame: a refused step never touches the accumulator,
    /// so the one update of the frame is all it
    /// gains, `1.0` per frame step with "Idle Animation" and `0.75`
    /// otherwise, and above the frequency's threshold the cycle takes its
    /// next step and the accumulator starts over.
    pub(super) fn update_pushing_animation(&mut self, step: u32) {
        let rate = if self.has_option(page_options::IDLE_ANIMATION) {
            DEFAULT_STEP_ACCUMULATION
        } else {
            WALK_ACCUMULATION
        };
        self.body.accumulator += rate * f64::from(step);
        if self.body.accumulator
            > animation_threshold_for(self.body.pattern_count, self.animation_frequency)
        {
            self.body.cycle_index =
                next_cycle_index(self.body.pattern_count, self.body.cycle_index);
            self.body.accumulator = 0.0;
        }
    }

    /// The idle animation of a character at rest:
    /// with "Idle Animation" the accumulator gains
    /// `0.75` per frame, and above the animation frequency's threshold the
    /// cycle takes its next step and the accumulator starts over; without
    /// it, the cycle is back at the base pattern.
    pub(super) fn update_idle_animation(&mut self, step: u32) {
        if !self.has_option(page_options::IDLE_ANIMATION) {
            self.reset_idle_animation();
            return;
        }
        self.body.accumulator += IDLE_ACCUMULATION * f64::from(step);
        if self.body.accumulator
            > animation_threshold_for(self.body.pattern_count, self.animation_frequency)
        {
            self.body.cycle_index =
                next_cycle_index(self.body.pattern_count, self.body.cycle_index);
            self.body.accumulator = 0.0;
        }
    }

    /// The cycle back at its base pattern and no progress.
    pub(super) fn reset_idle_animation(&mut self) {
        self.body.cycle_index = 0;
        self.body.accumulator = 0.0;
    }

    /// On a tile with no jump under way (the runners' entry test).
    pub(super) fn at_rest(&self) -> bool {
        !self.body.is_moving && self.jump == 0
    }
}
