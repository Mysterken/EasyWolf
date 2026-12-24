//! The hero's and the actors' movement: input steering, steps, pixel moves and the
//! followers.

use super::*;

/// Whether each party character was mid-step, and where it was drawn.
#[derive(Debug, Clone, Copy)]
struct PartyMarks {
    hero: (bool, (i32, i32)),
    followers: [(bool, (i32, i32)); crate::follower::FOLLOWER_COUNT],
}

impl EventRunner {
    /// Where `body` is drawn, in quarter pixels: a change over a movement phase is the delta
    /// its [`crate::motion_history::MotionHistory`] records.
    pub(super) fn drawn_quarter(&self, body: &Player) -> (i32, i32) {
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "a tile size is a few dozen pixels, exact in f32"
        )]
        let tile_px = self.tile_size as f32;
        quarter_pixels(body.render_position(tile_px))
    }

    /// Whether map event `index` is mid-step, and where it is drawn.
    pub(super) fn actor_mark(&self, index: usize) -> Option<(bool, (i32, i32))> {
        let actor = self.actors.get(index)?;
        Some((actor.body.is_moving, self.drawn_quarter(&actor.body)))
    }

    /// Ends map event `index`'s movement phase, begun at `before`.
    pub(super) fn record_actor_motion(&mut self, index: usize, before: Option<(bool, (i32, i32))>) {
        if let (Some((mid_step, drawn)), Some((_, now))) = (before, self.actor_mark(index))
            && let Some(actor) = self.actors.get_mut(index)
        {
            actor.body.motion.record(mid_step, now != drawn);
        }
    }

    fn movement_marks(&self, player: &Player) -> PartyMarks {
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "a tile size is a few dozen pixels, exact in f32"
        )]
        let tile_px = self.tile_size as f32;
        PartyMarks {
            hero: (player.is_moving, self.drawn_quarter(player)),
            followers: player.followers.each_ref().map(|follower| {
                (
                    follower.is_moving,
                    quarter_pixels(follower.render_position(tile_px)),
                )
            }),
        }
    }

    /// Ends the party's movement phase: each character's history takes in what it did since
    /// `before`. The one place a tick records the hero's and the followers' motion, so a step
    /// the input phase starts after the events counts from the next tick.
    fn record_party_motion(&self, player: &mut Player, before: PartyMarks) {
        let after = self.movement_marks(player);
        let (mid_step, drawn) = before.hero;
        player.motion.record(mid_step, after.hero.1 != drawn);
        for ((follower, (mid_step, drawn)), (_, now)) in player
            .followers
            .iter_mut()
            .zip(before.followers)
            .zip(after.followers)
        {
            follower.motion.record(mid_step, now != drawn);
        }
    }

    /// The hero's movement half (Game.exe, before the main
    /// event): a step under way advances, also while an event runs
    /// (Game.exe's character step has no such check), or the hero follows its forced route;
    /// a hero that arrives on a tile while no event runs marks the
    /// player-touch events whose area holds it (trigger 3),
    /// and every tick it is on a tile, the event-touch ones (trigger 4).
    pub(super) fn move_hero(
        &mut self,
        player: &mut Player,
        steering: Option<Direction>,
        held: bool,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        self.sync_hero_animation(player);
        let (was_moving, from) = (player.is_moving, player.position());
        let before = self.movement_marks(player);
        // A step the hero committed on the tick it arrived is taken back before it runs a
        // tick when a held direction is no longer allowed, or, with
        // `walk_release_stops`, when it is let go. Game.exe keeps a released step.
        let released = !held && !self.walk_release_stops;
        player.begin_tick(self.hero.has_forced_route() || steering.is_some() || released);
        // The hero's motion advances first; the forced route steps only after
        // the player-touch check of the tile it came to rest on.
        let mut ready = false;
        if self.hero.has_forced_route() {
            std::mem::swap(&mut self.hero.body, player);
            ready = self.hero.advance_motion(self.world.frame_step);
            std::mem::swap(&mut self.hero.body, player);
        } else {
            player.advance_step_by(self.world.frame_step);
        }
        let arrived = was_moving && player.position() != from;
        let mut touched = false;
        if arrived && !self.interpreter.is_running() {
            let hits = self.at_hero(events, player, &[TRIGGER_PLAYER_TOUCH]);
            touched = !hits.is_empty();
            for index in hits {
                self.mark(index);
            }
        }
        if ready && !touched && self.hero.has_forced_route() {
            self.step_hero(player, events, map, None);
        }
        // A step of the hero's own walk brings the column a route command (50 to 52, 56, 57) left
        // it standing on back to the sheet's neutral one; a hero that stands keeps it.
        if player.is_moving && !self.hero.has_forced_route() {
            self.hero.pattern =
                crate::animation::neutral_column(self.character_settings.pattern_count);
        }
        self.tick_followers(player, events, map);
        self.record_party_motion(player, before);
        player.tick_walking_pose_by(self.world.frame_step);
        self.hero.effects.tick();
        if self.interpreter.is_running() {
            return;
        }
        // The touch check marks trigger 4 every frame the hero is on a tile.
        if !player.is_moving {
            self.mark_at_hero(events, player, &[TRIGGER_EVENT_TOUCH]);
        }
    }

    /// The direction `control` walks the hero in by the settled code of settings byte 2's mode,
    /// with the directions command 126 disabled for movement taken out.
    pub(super) fn hero_direction(&self, control: &ControlInput) -> Option<Direction> {
        let movement = self.world.key_permissions.movement;
        control
            .directions
            .hero(self.character_settings.directions)
            .and_then(|direction| movement.walkable(direction))
    }

    /// The hero's input half (Game.exe, after the main
    /// event and the parallel common events). Only a hero at rest,
    /// with no main event (system variable 13; `busy`: one runs
    /// or waits to start) and no forced route takes input:
    /// - a held direction starts a step; one blocked straight ahead marks
    ///   the player-touch and event-touch events whose area holds the tile
    ///   it runs into and that are not on the floor;
    /// - then, if the hero is still at rest, a confirm press marks the
    ///   action-key events (see [`Self::mark_action_events`]).
    ///
    /// The marked events start on the next tick, when the main event is
    /// free; a step started here takes its first step on the next tick too.
    pub(super) fn steer_hero(
        &mut self,
        player: &mut Player,
        busy: bool,
        control: &ControlInput,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        if self.hero.has_forced_route() || player.is_moving {
            return;
        }
        if busy {
            player.reset_animation();
            return;
        }
        // A transition that holds the events holds the hero's walking
        // and action key too.
        if self
            .world
            .screen_transition
            .holds_events(&self.world.transition)
        {
            return;
        }
        // The hero walks by the settled code of settings byte 2's mode,
        // settled from every key held. Directions and
        // the action key command 126 disabled for movement do nothing: no
        // step, no turn, no check. A diagonal
        // keeps its enabled part.
        let movement = self.world.key_permissions.movement;
        let direction = self.hero_direction(control);
        let control = movement.filter_control(control);
        let every_step = self.compat.touch_checks_every_step;
        let bumped = if self.step_unit == StepUnit::Half || player.step_units.is_some() {
            self.with_unit_occupants(events, None, None, |this, occupants| {
                let world = UnitOccupants {
                    world: map,
                    occupants,
                    mover_is_hero: true,
                    mover_has_graphic: true,
                };
                let world = NoClip {
                    world: &world,
                    enabled: this.world.no_clip,
                };
                player.walk_toward(direction, &world, every_step)
            })
        } else {
            self.with_solid_tiles(
                events,
                None,
                (player.position(), self.hero_full_hitbox),
                &[],
                |this, occupied| {
                    let world = WithOccupants {
                        world: map,
                        occupied,
                    };
                    let world = NoClip {
                        world: &world,
                        enabled: this.world.no_clip,
                    };
                    player.walk_toward(direction, &world, every_step)
                },
            )
        };
        if let Some(target) = bumped {
            self.mark_bumped(events, map, target);
        }
        if control.pressed.action && !player.is_moving {
            self.mark_action_events(events, map, player);
        }
    }

    /// For a host that walks the hero along a route of its own: runs the bump
    /// check of `Self::steer_hero` for the hero's last route step when the
    /// map or a character refused it, so that a walk ending against a tile
    /// the player-touch and event-touch events cover (see
    /// `Self::mark_bumped`) starts them as a held direction key does. The
    /// step is read once, and none counts while the main event runs. Returns
    /// whether a refused step was bumped.
    ///
    /// Not Game.exe behaviour for routes: whether its hero routes bump is
    /// unconfirmed, so the engine's own routes never call this.
    pub fn bump_refused_hero_step(
        &mut self,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> bool {
        let attempt = self.hero.take_step_attempt();
        match attempt {
            Some(StepAttempt {
                target,
                refused: true,
            }) if !self.interpreter.is_running() => {
                self.mark_bumped(events, map, target);
                true
            }
            _ => false,
        }
    }

    /// How many tiles the plan has that Auto Move (route command 61, the
    /// large search budget) would make for the hero to reach tile `goal`
    /// from where `player` is, among the characters as they stand now: the
    /// search the route starts with, asked without starting a route. `None`:
    /// no path, or the search is out of budget, which a route skipping blocked
    /// walks does not walk either.
    pub fn hero_walk_length(
        &self,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        player: &Player,
        goal: (i32, i32),
    ) -> Option<usize> {
        let entities = self.path_entities(events, player);
        let tiles = map.unit_tiles();
        let at = player.position();
        let mover = PathMover {
            id: find_path::HERO,
            position: (at.x, at.y),
            heading: self
                .hero
                .last_direction()
                .unwrap_or(player.facing)
                .to_delta(),
            full_hitbox: self.hero_full_hitbox,
            eight_directions: self.character_settings.directions == 8,
            loops: self.map_loop,
            tiles: &tiles,
            entities: &entities,
        };
        Plan::start(&mover, goal, REPLAN | LARGE_BUDGET).map(|plan| plan.len())
    }

    /// One frame of actor `index` ([`EventActor::tick`]), blocked by the map,
    /// the player (its tile and step target) and the other solid actors. An
    /// event showing no page still animates and runs its forced route, but
    /// never moves by itself.
    pub(super) fn move_actor(
        &mut self,
        index: usize,
        player: &Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        autonomous: bool,
        start: Option<MoveRoute>,
    ) {
        let Some(actor) = self.actors.get(index) else {
            return;
        };
        let page = events
            .get(index)
            .and_then(|event| self.active_page_at(index, event));
        // An actor the tick leaves where it is, or whose move timer has not
        // run out, reads no obstacles: skip building the tables of them.
        let frame_step = self.world.frame_step;
        if start.is_none() && !actor.needs_route_world(page, autonomous, frame_step) {
            if let Some(actor) = self.actors.get_mut(index) {
                actor.tick_without_world(page, autonomous, frame_step);
            }
            return;
        }
        let actor_half = self
            .actors
            .get(index)
            .is_some_and(|actor| actor.body.step_units.is_some());
        if self.step_unit == StepUnit::Half || actor_half {
            self.with_unit_occupants(events, Some(index), Some(player), |this, occupants| {
                let world = UnitOccupants {
                    world: map,
                    occupants,
                    mover_is_hero: false,
                    mover_has_graphic: page.is_some_and(|page| {
                        this.actors
                            .get(index)
                            .is_some_and(|actor| Self::shows_graphic(actor, page))
                    }),
                };
                this.tick_actor(index, page, player, events, map, &world, autonomous, start);
            });
        } else {
            // The hero stands where its step goes, as an actor does
            // ([`EventActor::occupied_tile`]).
            let hero_tiles = [(player.target_x, player.target_y)];
            // A pass-through hero blocks no event, as in half-tile movement.
            let behind = if self.hero.has_option(page_options::PASS_THROUGH) {
                &hero_tiles[..0]
            } else {
                &hero_tiles[..]
            };
            let mover = self
                .actors
                .get(index)
                .map_or((HalfPoint::of_tile(0, 0), false), |actor| {
                    (actor.position(), actor.has_option(page_options::HITBOX_1X1))
                });
            self.with_solid_tiles(events, Some(index), mover, behind, |this, occupied| {
                let world = WithOccupants {
                    world: map,
                    occupied,
                };
                this.tick_actor(index, page, player, events, map, &world, autonomous, start);
            });
        }
        // a step refused, or tried by a page with a range,
        // checks for the hero where it leads.
        let ranged = page.is_some_and(|p| p.contact_width != 0 || p.contact_height != 0);
        if let Some(attempt) = self
            .actors
            .get_mut(index)
            .and_then(EventActor::take_step_attempt)
            && (attempt.refused || ranged)
        {
            self.mark_if_touching(events, map, player, index, attempt.target);
        }
    }

    /// One frame of actor `index` showing `page` (none: only its forced
    /// route), its steps tested against `world`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tick_actor<C: CollisionWorld>(
        &mut self,
        index: usize,
        page: Option<&WolfEventPage>,
        player: &Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        world: &C,
        autonomous: bool,
        start: Option<MoveRoute>,
    ) {
        let Some(event) = events.get(index) else {
            return;
        };
        let mut entities = std::mem::take(&mut self.scratch.entities);
        self.path_entities_into(events, player, &mut entities);
        let context = RouteContext {
            map,
            world,
            leader: (player.tile_x, player.tile_y),
            hero: Self::hero_position(player),
            settings: self.character_settings,
            map_loop: self.map_loop,
            compat: self.compat,
            entities: &entities,
            frame_step: self.world.frame_step,
            tile_size: self.tile_size,
            followers: &player.followers,
        };
        let scope = EventScope {
            map_id: self.map_id,
            event_id: event.id,
        };
        let mut host = RouteWorld::new(&mut self.world, &mut self.route_sounds, scope);
        if let Some(actor) = self.actors.get_mut(index) {
            match (start, page) {
                (Some(request), _) => actor.start_forced_route(
                    request.route,
                    request.common_event,
                    &context,
                    &mut host,
                ),
                (None, Some(page)) => actor.tick(page, &context, &mut host, autonomous),
                (None, None) => actor.tick_forced(&context, &mut host),
            }
        }
        self.scratch.entities = entities;
    }

    /// Moves the hero (`index` `None`) or map event `index` by `(x, y)`
    /// pixels ([`Player::pixel_move`]).
    pub(super) fn pixel_move(
        &mut self,
        index: Option<usize>,
        x: i32,
        y: i32,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        let tile_size = self.tile_size;
        match index {
            None => {
                let occupants = self.unit_occupants(events, None, None);
                let world = UnitOccupants {
                    world: map,
                    occupants: &occupants,
                    mover_is_hero: true,
                    mover_has_graphic: true,
                };
                let world = NoClip {
                    world: &world,
                    enabled: self.world.no_clip,
                };
                player.pixel_move(x, y, tile_size, &world);
            }
            Some(index) => {
                let has_graphic = events
                    .get(index)
                    .and_then(|event| self.active_page_at(index, event))
                    .is_some_and(|page| {
                        self.actors
                            .get(index)
                            .is_some_and(|actor| Self::shows_graphic(actor, page))
                    });
                let occupants = self.unit_occupants(events, Some(index), Some(player));
                let world = UnitOccupants {
                    world: map,
                    occupants: &occupants,
                    mover_is_hero: false,
                    mover_has_graphic: has_graphic,
                };
                if let Some(actor) = self.actors.get_mut(index) {
                    actor.body.pixel_move(x, y, tile_size, &world);
                }
            }
        }
    }

    /// One pass of the hero's route runner: its next frame, or, with
    /// `start`, the pass command 201's setter runs on the route it installs
    /// ([`EventActor::start_forced_route`]). Steps are tested against the
    /// map and the solid events.
    pub(super) fn step_hero(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        start: Option<MoveRoute>,
    ) {
        if self.step_unit == StepUnit::Half || player.step_units.is_some() {
            self.with_unit_occupants(events, None, None, |this, occupants| {
                let world = UnitOccupants {
                    world: map,
                    occupants,
                    mover_is_hero: true,
                    mover_has_graphic: true,
                };
                this.step_hero_with(player, events, map, &world, start);
            });
        } else {
            self.with_solid_tiles(
                events,
                None,
                (player.position(), self.hero_full_hitbox),
                &[],
                |this, occupied| {
                    let world = WithOccupants {
                        world: map,
                        occupied,
                    };
                    this.step_hero_with(player, events, map, &world, start);
                },
            );
        }
    }

    /// [`Self::step_hero`] against `world`.
    pub(super) fn step_hero_with<C: CollisionWorld>(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        world: &C,
        start: Option<MoveRoute>,
    ) {
        let mut entities = std::mem::take(&mut self.scratch.entities);
        self.path_entities_into(events, player, &mut entities);
        // The player is swapped into the hero's body while the route runs.
        let followers = player.followers.clone();
        let world = NoClip {
            world,
            enabled: self.world.no_clip,
        };
        let context = RouteContext {
            map,
            world: &world,
            leader: (player.tile_x, player.tile_y),
            hero: Self::hero_position(player),
            settings: self.character_settings,
            map_loop: self.map_loop,
            compat: self.compat,
            entities: &entities,
            frame_step: self.world.frame_step,
            tile_size: self.tile_size,
            followers: &followers,
        };
        let mut host = RouteWorld::new(
            &mut self.world,
            &mut self.route_sounds,
            trigger_scope(self.map_id),
        );
        std::mem::swap(&mut self.hero.body, player);
        let speed_before = self.hero.move_speed;
        match start {
            Some(request) => self.hero.start_forced_route(
                request.route,
                request.common_event,
                &context,
                &mut host,
            ),
            None => self.hero.run_forced_route(&context, &mut host),
        }
        std::mem::swap(&mut self.hero.body, player);
        self.sync_hero_animation(player);
        // Route command 29 sets the hero's one move speed: the steps its keys take as well as its
        // route's (the dash common event sets it while a key is held).
        if self.hero.move_speed != speed_before {
            player.set_move_speed(self.hero.move_speed);
        }
        self.scratch.entities = entities;
        // The hero is party slot 0 in Game.exe: a
        // route's graphic is the leader's sprite, taken once so that a later
        // party change is not undone by it.
        if let Some(file) = self.hero.sprite.take() {
            self.world.party.set(1, &file);
        }
    }

    /// The route settings of follower `slot` (0 for party position 2):
    /// its opacity and the sheet route command 44 set. `None` past the last
    /// follower.
    pub fn follower_actor(&self, slot: usize) -> Option<&EventActor> {
        self.follower_actors.get(slot)
    }

    /// [`Self::follower_actor`] for a caller that sets the route settings
    /// directly, as a host test seeding a sheet does.
    pub fn follower_actor_mut(&mut self, slot: usize) -> Option<&mut EventActor> {
        self.follower_actors.get_mut(slot)
    }

    /// One frame of each follower running a forced route (command 201 on
    /// `-3..=-7`); the others trail the hero as the player moves
    /// them.
    pub(super) fn tick_followers(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        for k in 0..self.follower_actors.len() {
            if self
                .follower_actors
                .get(k)
                .is_some_and(EventActor::has_forced_route)
            {
                self.step_follower(k, player, events, map, None);
            }
        }
    }

    /// One pass of follower `k`'s route runner, as [`Self::step_hero`] does
    /// the hero's; steps are tested against the map and the solid events.
    /// The follower is led by its route while it runs, and trails the hero
    /// again once it ends.
    pub(super) fn step_follower(
        &mut self,
        k: usize,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        start: Option<MoveRoute>,
    ) {
        let follower_half = self
            .follower_actors
            .get(k)
            .is_some_and(|actor| actor.effective_step_units(self.step_unit).is_some());
        if self.step_unit == StepUnit::Half || follower_half {
            self.with_unit_occupants(events, None, None, |this, occupants| {
                let world = UnitOccupants {
                    world: map,
                    occupants,
                    mover_is_hero: true,
                    mover_has_graphic: true,
                };
                this.step_follower_with(k, player, events, map, &world, start);
            });
        } else {
            self.with_solid_tiles(
                events,
                None,
                (HalfPoint::of_tile(0, 0), self.hero_full_hitbox),
                &[],
                |this, occupied| {
                    let world = WithOccupants {
                        world: map,
                        occupied,
                    };
                    this.step_follower_with(k, player, events, map, &world, start);
                },
            );
        }
    }

    /// [`Self::step_follower`] against `world`.
    pub(super) fn step_follower_with<C: CollisionWorld>(
        &mut self,
        k: usize,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        world: &C,
        start: Option<MoveRoute>,
    ) {
        let mut entities = std::mem::take(&mut self.scratch.entities);
        self.path_entities_into(events, player, &mut entities);
        let followers = player.followers.clone();
        let context = RouteContext {
            map,
            world,
            leader: (player.tile_x, player.tile_y),
            hero: Self::hero_position(player),
            settings: self.character_settings,
            map_loop: self.map_loop,
            compat: self.compat,
            entities: &entities,
            frame_step: self.world.frame_step,
            tile_size: self.tile_size,
            followers: &followers,
        };
        let mut host = RouteWorld::new(
            &mut self.world,
            &mut self.route_sounds,
            trigger_scope(self.map_id),
        );
        let (Some(actor), Some(follower)) =
            (self.follower_actors.get_mut(k), player.followers.get_mut(k))
        else {
            self.scratch.entities = entities;
            return;
        };
        actor.body.step_units = player.step_units;
        actor.body.full_hitbox = player.full_hitbox;
        actor.body.speed_table = player.speed_table;
        actor.body.pattern_count = player.pattern_count;
        actor.body.tile_size = player.tile_size;
        // A route that never moves the follower (a repeating "face the leader") leaves it on the
        // hero's trail, which then owns its steps: the route runs only while the follower is at
        // rest, or it would advance a step under way a second time.
        if start.is_none() && follower.is_moving && !actor.forced_route_moves() {
            follower.routed = false;
            self.scratch.entities = entities;
            return;
        }
        follower.lend_to(&mut actor.body);
        match start {
            Some(request) => {
                actor.start_forced_route(request.route, request.common_event, &context, &mut host);
            }
            None => actor.tick_hero(&context, &mut host),
        }
        follower.take_from(&actor.body);
        follower.routed = actor.forced_route_moves();
        // Follower k is party position k + 2: a route's graphic is that slot's
        // sprite, taken once so that a later party change replaces it.
        let sprite = actor.sprite.take();
        self.scratch.entities = entities;
        if let (Some(file), Ok(position)) = (sprite, i32::try_from(k.saturating_add(2))) {
            self.world.party.set(position, &file);
        }
    }
}
