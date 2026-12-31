//! Gameplay: tap-to-walk, map transfers and scene transitions, and the camera.

use super::*;

/// What follows a hero transfer that command 220 or 174 made, once the hero is
/// on the other map (or the transfer was skipped).
#[derive(Debug)]
pub(super) enum FollowUp {
    /// Command 220 loaded a save: its tiles and actors replace the map's, and
    /// the hero faces `direction` (a numpad digit) with the opacity and the move speed the save
    /// held (`None`: an engine save, which leaves them).
    LoadedGame {
        events: Vec<wolf_core::SavedEvent>,
        tiles: Option<wolf_core::MapTiles>,
        direction: u8,
        hero_opacity: Option<u8>,
        hero_move_speed: Option<u8>,
        hero_route: Option<Box<wolf_core::SavedRoute>>,
        /// The hero's height off the ground as the save holds it; `None` leaves hers.
        hero_height: Option<i32>,
        /// The pictures the save attaches to characters.
        attachments: wolf_core::PictureAttachments,
        followers: Vec<wolf_core::FollowerPlace>,
        /// The characters the screen mask clips, as the save flags them; `None` leaves the
        /// flags as they are.
        masked_characters: Option<std::collections::BTreeSet<i32>>,
        /// The loaded system variable 66: the panorama the save shows, over the one the loaded
        /// map's settings pick. `None` for a save that holds no value for it (an engine save
        /// made before the variable was kept), which leaves the map's pick.
        panorama: Option<i32>,
    },
    /// Command 174: the start map is on screen as a new game's.
    ReturnToTitle,
}

impl EngineHost {
    /// The interaction a tap walk is going to make, until the hero has pressed Confirm, or the
    /// walk was ended.
    pub fn tap_interaction(&self) -> Option<TapInteraction> {
        self.tap_interaction
    }

    /// Whether the hero is walking to a tapped tile: the walk's route is still the hero's forced
    /// route. A route an event gave the hero since (or that ended) has taken the walk's place,
    /// even if the next tick has not dropped the walk's bookkeeping yet.
    pub fn is_tap_walking(&self) -> bool {
        self.tap_route.is_some() && self.tap_route.as_ref() == self.events.hero.forced_route()
    }

    /// Walks the hero to `target_tile` by auto-move (route command 61, the
    /// large search budget, "Skip" when blocked). Returns `false`, doing
    /// nothing, while an event runs or the input box is open (dialogue and
    /// choices are never interrupted) or while the game has a direction key of
    /// the hero's walking switched off (`Self::movement_locked`).
    ///
    /// With [`Self::tap_interact`] on, a tap on a tile that holds a map event with an active
    /// action-key page (trigger 0, the page shown now) instead walks to the tile, nearest by path
    /// length, from which pressing the action key would reach that event
    /// (`Self::plan_tap_interaction`), turns the hero toward it and presses Confirm once, as
    /// if the player had walked there, faced it and pressed the key. The ring stays on the
    /// tapped tile. A tap on such an event with no reachable stand tile walks as a tap always
    /// did, and does not interact. A hero already standing where the key would reach the event
    /// turns and presses at once, without a walk.
    ///
    /// [`Self::tap_dash_mode`] says whether the walk holds the Sub key on its way: never
    /// ([`TapDashMode::Off`]); when this tap follows the last one that started a walk within
    /// 30 ticks, on its tile or one beside it ([`TapDashMode::DoubleTap`]); or when the goal
    /// is 4 tiles or more from the hero ([`TapDashMode::AutoFar`]).
    ///
    /// An `EasyWolf` host rule, not Game.exe behaviour. The press is made by
    /// `Self::update_tap_to_walk` when the walk ends.
    pub fn start_tap_to_walk(&mut self, target_tile: (i32, i32)) -> bool {
        if self.events.is_busy()
            || self.events.shown_message().is_some()
            || self.text_entry.is_some()
            || self.movement_locked()
        {
            return false;
        }
        // A forced route an event issued is not the walk's to overwrite.
        if self.events.hero.forced_route().is_some()
            && self.tap_route.as_ref() != self.events.hero.forced_route()
        {
            return false;
        }
        self.tap_interaction = None;
        let tile_size = i32::try_from(self.tile_size).unwrap_or(i32::MAX);
        let plan = self
            .tap_interact
            .then(|| self.plan_tap_interaction(target_tile))
            .flatten();
        let goal = plan.map_or(target_tile, |plan| plan.stand);
        if let Some(plan) = plan {
            self.tap_ring = Some(TapRing::at_tile(target_tile, tile_size));
            if self.hero_rests_on(plan.stand) {
                self.cancel_tap_to_walk();
                self.press_for(plan);
                return true;
            }
            self.tap_interaction = Some(plan);
        }
        let route = MovementRoute {
            unknown: [0; 5],
            flags: ROUTE_SKIP,
            commands: vec![RouteCommand {
                id: route::AUTO_MOVE_LARGE,
                args: vec![goal.0, goal.1],
            }],
        };
        // A step an earlier route of the hero's tried is not this walk's.
        self.events.hero.take_step_attempt();
        self.events.hero.force_host_route(route.clone());
        self.tap_route = Some(route);
        self.tap_dashing = self.tap_walk_dashes(target_tile, goal);
        self.tap_ring = Some(TapRing::at_tile(target_tile, tile_size));
        true
    }

    /// Whether the walk a tap on `target_tile` starts toward `goal` runs
    /// ([`Self::tap_dash_mode`]); a double tap's first half is noted here.
    fn tap_walk_dashes(&mut self, target_tile: (i32, i32), goal: (i32, i32)) -> bool {
        let apart =
            |a: (i32, i32), b: (i32, i32)| a.0.abs_diff(b.0).saturating_add(a.1.abs_diff(b.1));
        match self.tap_dash_mode {
            TapDashMode::Off => false,
            TapDashMode::DoubleTap => {
                let now = self.tick_count;
                self.last_tap_walk
                    .replace((target_tile, now))
                    .is_some_and(|(tile, tick)| {
                        now.wrapping_sub(tick) <= TAP_DASH_DOUBLE_TAP_TICKS
                            && apart(tile, target_tile) <= TAP_DASH_DOUBLE_TAP_TILES
                    })
            }
            TapDashMode::AutoFar => {
                apart((self.player.tile_x, self.player.tile_y), goal) >= TAP_DASH_FAR_TILES
            }
        }
    }

    /// Whether this tick's `input` is to hold Sub for a tap walk that runs
    /// ([`Self::tap_dash_mode`]), so the game's own dash script speeds the hero up. Not on a
    /// tick that is about to end the walk (`Self::update_tap_to_walk`: an event or a message
    /// that started, a direction key or Cancel, a movement lock), where Sub would reach
    /// whatever took the walk's place.
    ///
    /// An `EasyWolf` host rule, not Game.exe behaviour.
    pub(super) fn tap_walk_holds_sub(&self, input: &InputSnapshot) -> bool {
        self.tap_dashing
            && self.is_tap_walking()
            && !self.events.is_busy()
            && self.events.shown_message().is_none()
            && !self.movement_locked()
            && !(input.up || input.down || input.left || input.right || input.cancel)
    }

    /// Whether the game has switched off a direction key of the hero's walking (command 126,
    /// "Movement"): a walk is a run of those key presses, so a tap does not start one, and one under
    /// way ends. A game locks the hero this way while its own screen reads the keys, such as a
    /// button-mashing escape that a parallel event runs, where Game.exe's hero stays put.
    pub(super) fn movement_locked(&self) -> bool {
        !self
            .events
            .world
            .key_permissions
            .movement
            .walks_every_direction()
    }

    /// The direction key the parallel interpreters' key reads (command 123, basic keys) see as
    /// held this tick: the direction of the hero's step while a tap walk
    /// ([`Self::start_tap_to_walk`]) is under way and the hero is stepping, else none. A game
    /// that waits for "any direction" on a map (a v2.0 game's room-name label, Common Event 76)
    /// is written for a player on the keys; a tap walk sends none, so without this its label
    /// would never end.
    ///
    /// An `EasyWolf` host rule, not Game.exe behaviour. It feeds only that read
    /// ([`EventRunner::set_walk_key`]): not the hero's own input (the walk would drive itself),
    /// not [`Self::update_tap_to_walk`] (it would cancel the walk), not the confirm, cancel and
    /// sub keys (a walk that runs holds Sub in the input itself,
    /// `Self::tap_walk_holds_sub`), the keyboard and pad devices or the mouse. A read still
    /// counts as a basic-key read ([`EventWorld::basic_key_reads`]), as for a real key.
    pub(super) fn tap_walk_step_key(&self) -> Option<Direction> {
        (self.tap_route.is_some() && self.player.is_moving).then_some(self.player.facing)
    }

    /// Stops a walk begun by [`Self::start_tap_to_walk`], and the interaction it was going to
    /// make; a route an event gave the hero is left alone.
    pub fn cancel_tap_to_walk(&mut self) {
        self.tap_interaction = None;
        self.tap_dashing = false;
        if let Some(route) = self.tap_route.take()
            && self.events.hero.forced_route() == Some(&route)
        {
            self.events.hero.cancel_forced_route();
        }
    }

    /// Whether the hero stands at rest exactly on the middle of `tile`.
    pub(super) fn hero_rests_on(&self, tile: (i32, i32)) -> bool {
        let player = &self.player;
        !player.is_moving && player.half == (0, 0) && (player.tile_x, player.tile_y) == tile
    }

    /// Where the hero would stand to reach the event on `tile` with the action key, if a tap on
    /// `tile` is one on a map event with an active action-key page and some tile can be reached
    /// from which the key reaches it.
    ///
    /// "The event holds the tile" is [`EventRunner::event_tiles`], the cells the path search
    /// holds for it; "the key reaches it" is [`EventRunner::action_targets`], asked of a copy of
    /// the hero placed on each tile within [`TAP_INTERACT_RADIUS`] of `tile` that it can stand on
    /// (the map lets it land and no solid event holds it), facing each way. The nearest by path
    /// length wins ([`EventRunner::hero_walk_length`], the search the walk's own route starts
    /// with), then the nearest to `tile` by Manhattan distance, then the facing in the order up,
    /// down, left, right, then the tile in row order. At most [`TAP_INTERACT_SEARCHES`] stand
    /// tiles are searched, the nearest to the hero by Manhattan distance first.
    pub(super) fn plan_tap_interaction(&self, tile: (i32, i32)) -> Option<TapInteraction> {
        let events = &self.map.events;
        let holders: Vec<usize> = (0..events.len())
            .filter(|&index| {
                let action = self
                    .events
                    .active_page_at(index, &events[index])
                    .is_some_and(|page| page.trigger_type == TRIGGER_ACTION_KEY);
                action
                    && self
                        .events
                        .actors
                        .get(index)
                        .is_some_and(|actor| !actor.is_erased())
                    && self.events.event_tiles(events, index).contains(&tile)
            })
            .collect();
        if holders.is_empty() {
            return None;
        }
        let world = MapCollision::new(&self.map, &self.tileset);
        let solid = self.events.solid_event_tiles(events);
        let mut stands: Vec<((i32, i32), Direction)> = Vec::new();
        // Whether the hero standing at `stand` and facing `facing` reaches a holder.
        let reaches = |stand: (i32, i32), facing| {
            let mut hero = self.player.clone();
            hero.warp_to(HalfPoint::of_tile(stand.0, stand.1));
            hero.facing = facing;
            let reached = self.events.action_targets(events, &world, &hero);
            holders.iter().any(|index| reached.contains(index))
        };
        for dy in -TAP_INTERACT_RADIUS..=TAP_INTERACT_RADIUS {
            for dx in -(TAP_INTERACT_RADIUS - dy.abs())..=(TAP_INTERACT_RADIUS - dy.abs()) {
                let stand = (tile.0 + dx, tile.1 + dy);
                if !world.can_land(stand.0, stand.1) || solid.contains(&stand) {
                    continue;
                }
                let facings = TAP_INTERACT_FACINGS.into_iter();
                stands.extend(
                    facings
                        .filter(|&facing| reaches(stand, facing))
                        .map(|f| (stand, f)),
                );
            }
        }
        let hero = (self.player.tile_x, self.player.tile_y);
        let apart = |a: (i32, i32), b: (i32, i32)| a.0.abs_diff(b.0) + a.1.abs_diff(b.1);
        let mut tiles: Vec<(i32, i32)> = stands.iter().map(|&(stand, _)| stand).collect();
        tiles.sort_by_key(|&stand| (apart(stand, hero), stand.1, stand.0));
        tiles.dedup();
        if tiles.len() > TAP_INTERACT_SEARCHES {
            log::debug!(
                "tap on {tile:?}: {} stand tiles, only the nearest {TAP_INTERACT_SEARCHES} searched",
                tiles.len()
            );
            tiles.truncate(TAP_INTERACT_SEARCHES);
        }
        let lengths: HashMap<(i32, i32), usize> = tiles
            .into_iter()
            .filter_map(|stand| {
                let length = if self.hero_rests_on(stand) {
                    Some(0)
                } else {
                    self.events
                        .hero_walk_length(events, &world, &self.player, stand)
                };
                length.map(|length| (stand, length))
            })
            .collect();
        let (stand, facing) = stands
            .into_iter()
            .filter(|(stand, _)| lengths.contains_key(stand))
            .min_by_key(|&(stand, facing)| {
                let order = TAP_INTERACT_FACINGS
                    .iter()
                    .position(|&candidate| candidate == facing);
                (lengths[&stand], apart(stand, tile), order, stand.1, stand.0)
            })?;
        let event = *holders.iter().find(|&&index| {
            let mut hero = self.player.clone();
            hero.warp_to(HalfPoint::of_tile(stand.0, stand.1));
            hero.facing = facing;
            self.events
                .action_targets(events, &world, &hero)
                .contains(&index)
        })?;
        Some(TapInteraction {
            event,
            stand,
            facing,
            tile,
        })
    }

    /// Turns the hero as `plan` says and, if the action key would still reach the event from
    /// here, presses Confirm once (the pulse the next tick reads). If it would not (an event that
    /// moves has left, the hero is elsewhere) nothing is done at all: no turn, no press.
    pub(super) fn press_for(&mut self, plan: TapInteraction) {
        if !self.hero_rests_on(plan.stand) || self.events.is_busy() {
            return;
        }
        let mut hero = self.player.clone();
        hero.facing = plan.facing;
        let world = MapCollision::new(&self.map, &self.tileset);
        if self
            .events
            .action_targets(&self.map.events, &world, &hero)
            .contains(&plan.event)
        {
            self.player.facing = plan.facing;
            self.assist_pulse.0 = true;
        }
    }

    /// One tick of tap-to-walk, before the events run: an event that
    /// started since the last tick, a direction key or cancel ends the walk,
    /// a finished route clears it, and a new press of the left button on an
    /// idle map starts one, unless a direction key or cancel is held then. The tap's pulse moves on a tick.
    ///
    /// A walk to an event ([`Self::tap_interact`], see [`Self::start_tap_to_walk`]) that ends
    /// with the hero at rest on the planned stand tile turns the hero and presses Confirm once
    /// if the action key still reaches the event from there, so a moving event that has left
    /// is not talked to. A walk that was cancelled (a direction key, Cancel, an event, a new tap,
    /// a map change, the title), one an event's route took over, and one that ended anywhere
    /// else make no press and no turn. A click on a desktop goes through the same mouse state,
    /// so it interacts too.
    ///
    /// A walk whose last step was refused (a blocked tile, a solid event) bumps what a held key
    /// would ([`EventRunner::bump_refused_hero_step`]): an event whose player-touch area covers
    /// tiles the hero cannot enter starts. Only this walk does; a route an event gave the hero
    /// does not.
    ///
    /// An `EasyWolf` host rule, not Game.exe behaviour. "An event starts" is
    /// the main event's busy flag rising ([`EventRunner::is_busy`], the flag
    /// that also refuses a new walk): a parallel map or common event runs on
    /// its own interpreters and never raises it. The walk also ends in
    /// [`Self::load_transfer`] and [`Self::return_to_title`].
    pub(super) fn update_tap_to_walk(&mut self, input: &InputSnapshot) {
        if self.movement_locked() {
            self.cancel_tap_to_walk();
        }
        let running = self.events.is_busy() || self.events.shown_message().is_some();
        if running && !self.event_was_running {
            self.cancel_tap_to_walk();
        }
        self.event_was_running = running;
        if let Some(ring) = &mut self.tap_ring {
            ring.tick();
            if ring.is_finished() {
                self.tap_ring = None;
            }
        }
        self.follow_tap_route(input);
        self.finish_tap_interaction(input);
        let pressed = input.mouse.left && !self.mouse_was_down;
        self.mouse_was_down = input.mouse.left;
        // A game that reads the mouse has its own click handling, for a while after its last read
        // (the flag tells what the previous tick did: the events run after this).
        self.mouse_hold = if self.events.world.mouse_polled {
            MOUSE_OWNERSHIP_TICKS
        } else {
            self.mouse_hold.saturating_sub(1)
        };
        // A direction held would end the walk on the next tick, so none starts: a finger that
        // landed and dragged into a direction before this tick steers, and walks nowhere else.
        let keyed = input.up || input.down || input.left || input.right || input.cancel;
        if !(self.tap_to_walk && pressed) || keyed || self.mouse_hold > 0 {
            return;
        }
        // Pixels of the logical screen to a tile of the map, over the camera
        // origin the map was drawn with: the player taps what camera smoothing shows.
        let (eased_x, eased_y) = self.motion.smoothing_offset();
        let camera = Camera2D {
            x: self.camera.x + eased_x,
            y: self.camera.y + eased_y,
            ..self.camera.clone()
        }
        .rounded_origin();
        let tile_size = i32::try_from(self.tile_size).unwrap_or(i32::MAX).max(1);
        let (mouse_x, mouse_y) = self.unzoomed_screen_point(input.mouse.x, input.mouse.y);
        let world_x = mouse_x.saturating_add(camera.0);
        let world_y = mouse_y.saturating_add(camera.1);
        self.start_tap_to_walk((world_x.div_euclid(tile_size), world_y.div_euclid(tile_size)));
    }

    /// A point of the logical screen as it lies on the map before the map zoom scales it about its
    /// center (map zoom, commands 281 / 124): `center + (point - center) * 100 / percent`. The
    /// point itself at the neutral 100 %. An `EasyWolf` host rule, as the tap walk itself.
    pub(crate) fn unzoomed_screen_point(&self, x: i32, y: i32) -> (i32, i32) {
        let zoom = &self.events.world.map_zoom;
        let percent = i64::from(zoom.percent());
        if zoom.is_neutral() || percent <= 0 {
            return (x, y);
        }
        let (center_x, center_y) = zoom.center();
        let unzoom = |point: i32, center: i32| {
            let offset = i64::from(point).saturating_sub(i64::from(center));
            let unzoomed = i64::from(center) + offset.saturating_mul(100).div_euclid(percent);
            i32::try_from(unzoomed).unwrap_or(if unzoomed < 0 { i32::MIN } else { i32::MAX })
        };
        (unzoom(x, center_x), unzoom(y, center_y))
    }

    /// The tap walk under way: a key ends it; otherwise, the step the walk tried last is the
    /// hero's own while the slot holds the walk's route, or nothing (the route ended with it):
    /// the walk ran into a blocked tile or a solid event and ends, so it bumps what a held key
    /// would.
    fn follow_tap_route(&mut self, input: &InputSnapshot) {
        let Some(route) = &self.tap_route else {
            return;
        };
        if input.up || input.down || input.left || input.right || input.cancel {
            self.cancel_tap_to_walk();
            return;
        }
        let hero_route = self.events.hero.forced_route();
        let ours = hero_route.is_none() || hero_route == Some(route);
        let kept = hero_route == Some(route);
        if ours {
            let world = MapCollision::new(&self.map, &self.tileset);
            self.events.bump_refused_hero_step(&self.map.events, &world);
        }
        if !kept {
            // The route ended, or an event gave the hero its own.
            self.tap_route = None;
            self.tap_dashing = false;
            if !ours {
                self.tap_interaction = None;
            }
        }
    }

    /// The walk to an event is over: once the hero has come to rest, it talks (or, if the
    /// event has gone, does nothing). A key or an event ends the wait.
    fn finish_tap_interaction(&mut self, input: &InputSnapshot) {
        if self.tap_route.is_some() {
            return;
        }
        let Some(plan) = self.tap_interaction else {
            return;
        };
        let keyed = input.up || input.down || input.left || input.right || input.cancel;
        if keyed || self.events.is_busy() {
            self.tap_interaction = None;
        } else if !self.player.is_moving {
            self.tap_interaction = None;
            self.press_for(plan);
        }
    }

    /// Transfers the hero to `at` on map `map_id` and then does `follow_up`.
    /// A map in the archive of a streamed game that is not fetched yet is
    /// waited for ([`Self::pending_transfer`]): the game holds still and the
    /// follow-up is done when [`Self::resume_pending_transfer`] moves the
    /// hero, or when the transfer is given up on. A map that cannot be loaded
    /// is skipped with a warning, the follow-up done all the same.
    pub(super) fn transfer_waiting(&mut self, map_id: u32, at: HalfPoint, follow_up: FollowUp) {
        // A new game's start may be off its map (a title that hides the hero), and the
        // boot puts the hero there unchecked: so does the return to the title.
        let placement = if matches!(follow_up, FollowUp::ReturnToTitle) {
            Placement::Unchecked
        } else {
            Placement::Checked
        };
        match self.start_transfer(map_id, at, placement) {
            Err(TransferError::PendingHydration { .. }) => {
                self.pending_follow_up = Some(follow_up);
            }
            Ok(()) => self.finish_transfer(follow_up, true),
            Err(error) => {
                let skipped = match follow_up {
                    FollowUp::LoadedGame { .. } => "loaded position",
                    FollowUp::ReturnToTitle => "return to title",
                };
                self.record_fault(
                    FaultCategory::ScriptError,
                    format!("{skipped} skipped: {error:?}"),
                );
                self.finish_transfer(follow_up, false);
            }
        }
    }

    /// A loaded game replaces the hero: no route of the game that ended in the load goes on (a
    /// map transfer, by contrast, leaves the hero's route running). The route the save held her
    /// on does: a menu that keeps her on a repeating route still holds her after the load.
    fn restore_hero_route(&mut self, saved: Option<Box<wolf_core::SavedRoute>>) {
        self.events.hero.cancel_forced_route();
        if let Some(saved) = saved {
            self.events
                .hero
                .restore_forced_route(saved.route, saved.index);
        }
    }

    /// Does what follows a transfer that `moved` the hero or did not.
    pub(super) fn finish_transfer(&mut self, follow_up: FollowUp, moved: bool) {
        match follow_up {
            FollowUp::LoadedGame {
                events,
                tiles,
                direction,
                hero_opacity,
                hero_move_speed,
                hero_route,
                hero_height,
                attachments,
                followers,
                masked_characters,
                panorama,
            } => {
                self.restore_hero_route(hero_route);
                // The panorama is the save's (system variable 66), not the one the loaded map's
                // settings pick: -1 clears it on a map that keeps the current panorama.
                if let Some(panorama) = panorama {
                    self.restore_panorama(panorama);
                }
                if moved {
                    if let Some(tiles) = tiles {
                        tiles.apply_to(&mut self.map);
                    }
                    // A load of the map already shown is not a transfer within it: Game.exe
                    // builds the map again, so no event keeps what the game that ended in the
                    // load did to it (a route's opacity, a moved sheet, an erase) and the
                    // saved state goes over the pages' own.
                    self.events.reset_actors(&self.map.events);
                    self.events.restore_events(&events, &self.map.events);
                    if let Some(masked) = &masked_characters {
                        self.events
                            .restore_character_masks(masked, &self.map.events);
                    }
                }
                // Those of the game that ended in the load (the hero's too) are gone; the
                // save's come back. Set after the map's actors are placed, which takes the
                // pictures off the map's events.
                let attached = self.events.world.pictures.attachments_mut();
                *attached = attachments;
                if !moved {
                    attached.drop_map_events();
                }
                if let Some(facing) = Direction::from_numpad(direction) {
                    self.player.facing = facing;
                }
                // The followers stand where the save left them, not on the hero (the transfer
                // warped them there).
                if moved && !followers.is_empty() {
                    let places: Vec<_> = followers
                        .iter()
                        .map(|place| (place.position, Direction::from_numpad(place.direction)))
                        .collect();
                    self.player.place_followers(&places);
                }
                // The event that ended in the load may have hidden the hero (the game over
                // fades her out): she is as the save held her, not as that event left her.
                if let Some(opacity) = hero_opacity {
                    self.events.hero.opacity = opacity;
                }
                // Game.exe overwrites the hero's effect fields (flash, shake, blink, the opacity
                // offset of command 290 type 4) from the save: a title map that hid her with an
                // opacity offset of -255 must not leave her invisible in the loaded game.
                self.events.hero.effects = wolf_core::CharacterEffects::default();
                // Likewise the move speed: a game-over event can leave the hero
                // at speed 1, and Continue must not carry that into the loaded game.
                if let Some(speed) = hero_move_speed {
                    self.events.hero.move_speed = speed;
                    self.player.set_move_speed(speed);
                }
                // And the height off the ground, which route command 58 or a variable write may
                // have changed in the game that ended in the load.
                if let Some(height) = hero_height {
                    self.events.hero.height = height;
                }
                // A save holds no standing column: the hero stands on the sheet's neutral one,
                // not on a column a route of the game that ended in the load left her on.
                self.events.sync_hero_pattern();
            }
            FollowUp::ReturnToTitle => self.finish_return_to_title(),
        }
    }

    /// Writes the rectangles command 242 overwrote into the map, and
    /// reconnects the autotiles around them.
    pub(super) fn apply_map_chip_overwrites(&mut self) {
        let overwrites = std::mem::take(&mut self.events.world.map_chip_overwrites);
        if overwrites.is_empty() {
            return;
        }
        let mut grid = TileGrid {
            tiles: &mut self.map.tiles,
            width: i32::try_from(self.map.width).unwrap_or(i32::MAX),
            height: i32::try_from(self.map.height).unwrap_or(i32::MAX),
        };
        for overwrite in &overwrites {
            grid.overwrite(overwrite);
        }
    }

    /// Gives the map on screen the tileset command 241 named: its
    /// passability, base image and autotile images. The map's events keep
    /// their sheets. Without game files only the map's ID changes.
    pub(super) fn apply_tileset_request(&mut self) {
        let Some(tileset_id) = self.events.world.tileset_request.take() else {
            return;
        };
        if tileset_id == self.map.tileset_id {
            return;
        }
        self.map.tileset_id = tileset_id;
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let assets =
            AssetLoader::load_map_assets(files, &self.map, self.tile_size, &mut Vec::new());
        self.tileset = assets.tileset;
        self.rebase_tile_passability();
        self.base_texture = assets.base_texture;
        self.autotile_textures = assets.autotile_textures;
    }

    /// Takes the passability flags of the tileset just loaded as the ones
    /// command 240 changes and restores: a map load or command 241 drops
    /// every change an earlier command 240 made.
    pub(super) fn rebase_tile_passability(&mut self) {
        self.tileset.past_end_passes = self.events.compat.tiles_past_set_open;
        self.events.world.tile_passability.rebase(
            &self.tileset.passability_flags,
            self.tileset.auto_tile_files.len(),
        );
    }

    /// Copies the passability flags command 240 changed this tick into the
    /// tileset, so the next tick's collision, the touch walk and the renderer
    /// (whose tile priorities read `STAR_ABOVE` and `TRIANGLE_ABOVE` from it)
    /// all see them.
    pub(super) fn sync_tile_passability(&mut self) {
        let Some(live) = self.events.world.tile_passability.take_changed() else {
            return;
        };
        if live.len() == self.tileset.passability_flags.len() {
            self.tileset.passability_flags.copy_from_slice(live);
        }
    }

    /// Moves the characters in the game's own unit: half tiles
    /// when Game.dat settings byte 8 is not 1, as in the Sample Game. That is
    /// already the unit from [`Self::new`]; this restores it after a caller
    /// changed `events.step_unit`.
    pub fn use_game_step_unit(&mut self) {
        self.events.step_unit = self.game_step_unit;
    }

    /// Answers a keyboard input the events wait on: through the input box
    /// when [`Self::interactive_text_input`], else with
    /// `text_input_answer` at once.
    pub(super) fn answer_text_input(&mut self) {
        let Some(request) = self.events.world.text_input.request() else {
            self.text_entry = None;
            return;
        };
        if !self.interactive_text_input {
            let answer = self
                .text_input_answer
                .clone()
                .map_or(TextInputAnswer::Cancelled, TextInputAnswer::Entered);
            self.events.world.text_input.answer(answer);
            return;
        }
        let entry = self
            .text_entry
            .get_or_insert_with(|| TextEntry::new(request));
        self.events.world.text_input.set_typed(entry.text());
    }

    /// A key or typed text for the open input box; ignored without one.
    /// Enter answers the input with the text, Escape cancels it when the
    /// command allows (flag `0x1000`).
    pub fn text_entry_key(&mut self, key: EntryKey) {
        if self.text_entry.is_none() {
            return;
        }
        self.record_action(StartAction::Text(key.clone()));
        let Some(entry) = self.text_entry.as_mut() else {
            return;
        };
        let answer = entry.apply(key);
        self.events.world.text_input.set_typed(entry.text());
        if let Some(answer) = answer {
            self.events.world.text_input.answer(answer);
            self.text_entry = None;
        }
    }

    /// The input method is composing `text` for the open input box (empty: it stopped), with
    /// `selected` the part being converted as byte offsets; ignored without a box.
    pub fn text_entry_compose(&mut self, text: String, selected: Option<(usize, usize)>) {
        if let Some(entry) = self.text_entry.as_mut() {
            entry.compose(text, selected);
        }
    }

    /// Loads the rule image command 160 chose (Game.exe loads it with the
    /// command), once per file.
    pub(super) fn load_transition_image(&mut self) {
        let world = &self.events.world;
        let rows = [
            world.transition.image,
            world.screen_transition.overlay().and_then(|o| o.image),
        ];
        let Some(files) = self.files.as_deref() else {
            return;
        };
        let mut missing = Vec::new();
        for file in rows
            .into_iter()
            .flatten()
            .filter_map(|row| world.transition_image_file(row))
        {
            if let std::collections::hash_map::Entry::Vacant(slot) =
                self.transition_images.entry(file)
            {
                let texture = load_picture_texture(files, slot.key());
                if texture.is_none() {
                    missing.push(format!("transition image {:?} not found", slot.key()));
                }
                slot.insert(texture);
            }
        }
        for message in missing {
            self.record_fault(FaultCategory::MissingImage, message);
        }
    }

    /// Commands 130 and 162: the frozen frame fades out over
    /// the framebuffer, evenly or through command 160's rule image
    pub(super) fn draw_transition(&mut self) {
        let (Some(overlay), Some(frozen)) = (
            self.events.world.screen_transition.overlay(),
            &self.frozen_frame,
        ) else {
            return;
        };
        let images = &self.transition_images;
        let rule = overlay
            .image
            .and_then(|row| self.events.world.transition_image_file(row))
            .and_then(|file| images.get(&file)?.as_ref());
        let shown = if self.ui_scale > 1 {
            &mut self.presentation
        } else {
            &mut self.framebuffer
        };
        match rule {
            Some(rule) => apply_rule_transition(shown, frozen, rule, overlay.alpha),
            None => apply_transition(shown, frozen, overlay.alpha),
        }
    }

    /// Keeps the frame last drawn when the screen freezes (Game.exe copies
    /// the screen), until the transition that follows ends.
    /// Command 130 copies the frame shown at its start, and mode 2's second
    /// run the cleared screen.
    pub(super) fn capture_frozen_frame(&mut self) {
        let capture = self.events.world.screen_transition.take_capture();
        let screen = &self.events.world.screen_transition;
        if capture.is_none() {
            if !screen.frozen && !screen.is_running() {
                self.frozen_frame = None;
                return;
            }
            if self.frozen_frame.is_some() {
                return;
            }
        }
        // The frame last drawn, read back when the GPU drew it.
        self.sync_cpu_frame();
        // The frame shown, at its resolution; before the first
        // render the presentation is not drawn yet.
        if self.ui_scale > 1 && self.presentation.width == 0 {
            self.upscale_scene();
        }
        let shown = if self.ui_scale > 1 {
            &self.presentation
        } else {
            &self.framebuffer
        };
        let mut frozen = shown.clone();
        if capture == Some(ScreenCapture::Cleared) {
            frozen.clear(self.clear_color);
        }
        self.frozen_frame = Some(frozen);
        self.frozen_epoch = self.frozen_epoch.wrapping_add(1);
    }

    /// The files the map on screen refers to: where it transfers to and
    /// which character sheets, pictures and sounds its events use (see
    /// [`wolf_core::extract_scene_dependencies`]). A streaming host fetches
    /// them ahead of the player.
    pub fn current_scene_dependencies(&self) -> wolf_core::SceneDependencies {
        wolf_core::extract_scene_dependencies(&self.map)
    }

    /// Starts reading ahead, on worker threads, the pictures, character sheets and sounds the
    /// pages of the map on screen name ([`Self::current_scene_dependencies`]), the extra sheets
    /// its characters wear, and the panorama and fog images. An archive entry is decrypted and
    /// unpacked there, so the command that shows or plays it finds its bytes ready, and the
    /// pictures and sheets not loaded yet are decoded in the background, within a small memory
    /// limit. Nothing the game does depends on it: a file not read ahead yet is read when it is
    /// asked for, with the same bytes, and an image not decoded yet is decoded then, to the same
    /// pixels.
    pub(crate) fn prefetch_scene(&self) {
        let Some(warm) = &self.warm_files else {
            return;
        };
        let deps = self.current_scene_dependencies();
        // A `<CUT/..>` or `<DIV/..>` tag is no part of the file name.
        let pictures = deps
            .pictures
            .iter()
            .filter(|name| !self.picture_textures.contains_key(name.as_str()))
            .map(|name| ImageCrop::split(name).1);
        // Every file a sheet may be in: the first one the game has is the one loaded.
        let sheets: Vec<String> = deps
            .character_sheets
            .iter()
            .map(String::as_str)
            .chain(self.overlay_sheet_names())
            .filter(|name| {
                !name.is_empty()
                    && !self.event_textures.contains_key(*name)
                    && !self.missing_sprites.contains(*name)
            })
            .flat_map(event_sheet_paths)
            .collect();
        // Their loaders decode for themselves, so only the bytes are read ahead.
        let fog = self.fog.loaded_image(&self.events.world.databases);
        let backdrops = self
            .panorama_spec
            .iter()
            .map(|spec| spec.file.as_str())
            .chain(fog.as_deref());
        warm.warm_with_images(
            deps.audio_files.iter().map(String::as_str).chain(backdrops),
            pictures.chain(sheets.iter().map(String::as_str)),
        );
    }

    /// Moves the player to tile `(x, y)` on map `map_id`, loading the map
    /// with its tileset and images from [`Self::files`]. On error nothing
    /// changes.
    ///
    /// A map still being fetched is an error ([`TransferError::PendingHydration`]),
    /// as a missing one is: [`Self::transfer_to`] waits for it, and so do the
    /// transfers of command 220 (loading a save) and 174 (back to the title),
    /// which are made through it.
    pub fn transfer(&mut self, map_id: u32, x: i32, y: i32) -> Result<(), TransferError> {
        self.load_transfer(map_id, HalfPoint::of_tile(x, y), Placement::Checked)
    }

    /// [`Self::transfer`] to `at`, in half tiles. When
    /// the map is in the archive of a streamed game and not fetched yet, the
    /// transfer is kept ([`Self::pending_transfer`]) and the game holds still
    /// until [`Self::resume_pending_transfer`] finds the map.
    pub fn transfer_to(&mut self, map_id: u32, at: HalfPoint) -> Result<(), TransferError> {
        self.start_transfer(map_id, at, Placement::Checked)
    }

    /// [`Self::transfer_to`] with the given rule for a position off the map.
    pub(super) fn start_transfer(
        &mut self,
        map_id: u32,
        at: HalfPoint,
        placement: Placement,
    ) -> Result<(), TransferError> {
        // The pulse marks a tile of the map left.
        self.tap_ring = None;
        let result = self.load_transfer(map_id, at, placement);
        if let Err(TransferError::PendingHydration { map_id }) = result {
            self.pending_placement = placement;
            self.pending_transfer = Some(PendingTransfer {
                target_map_id: map_id,
                at,
            });
        }
        result
    }

    /// The transfer waiting for its map, if any.
    pub fn pending_transfer(&self) -> Option<PendingTransfer> {
        self.pending_transfer
    }

    /// Carries out the pending transfer if its map can be read now. `Ok(true)`
    /// when it moved, `Ok(false)` when there is none or the map is still on
    /// its way.
    ///
    /// # Errors
    ///
    /// The map arrived and cannot be used (it does not parse, or the hero's
    /// position is outside it); the transfer is dropped, as a skipped one is.
    pub fn resume_pending_transfer(&mut self) -> Result<bool, TransferError> {
        let Some(pending) = self.pending_transfer else {
            return Ok(false);
        };
        match self.load_transfer(pending.target_map_id, pending.at, self.pending_placement) {
            Ok(()) => {
                self.pending_transfer = None;
                self.finish_pending(true);
                Ok(true)
            }
            Err(TransferError::PendingHydration { .. }) => Ok(false),
            Err(error) => {
                self.pending_transfer = None;
                self.finish_pending(false);
                Err(error)
            }
        }
    }

    /// Drops the pending transfer, as if the map were missing: the game goes
    /// on where it is.
    pub fn cancel_pending_transfer(&mut self) {
        if self.pending_transfer.take().is_some() {
            self.finish_pending(false);
        }
    }

    /// Does what the pending transfer left for after it, if anything.
    pub(super) fn finish_pending(&mut self, moved: bool) {
        if let Some(follow_up) = self.pending_follow_up.take() {
            self.finish_transfer(follow_up, moved);
        }
    }

    pub(super) fn load_transfer(
        &mut self,
        map_id: u32,
        at: HalfPoint,
        placement: Placement,
    ) -> Result<(), TransferError> {
        // A tap walk aims at a tile of the map left (an EasyWolf host rule).
        self.cancel_tap_to_walk();
        self.last_tap_walk = None;
        if map_id == self.events.map_id {
            return self.transfer_within_map(at, placement);
        }
        let files = self
            .files
            .as_deref()
            .ok_or(TransferError::NoDataDirectory)?;
        let Some(map) = AssetLoader::load_map_by_id(files, map_id) else {
            let pending = AssetLoader::map_file_candidates(files, map_id)
                .iter()
                .any(|path| files.is_pending(path));
            return Err(if pending {
                TransferError::PendingHydration { map_id }
            } else {
                TransferError::MapNotFound { map_id }
            });
        };
        let at = placed(map_id, at, (map.width, map.height), placement)?;
        let MapAssets {
            tileset,
            base_texture,
            autotile_textures,
            event_textures,
        } = AssetLoader::load_map_assets(files, &map, self.tile_size, &mut Vec::new());
        self.map = map;
        self.motion.transferred();
        self.tileset = tileset;
        self.rebase_tile_passability();
        self.base_texture = base_texture;
        self.autotile_textures = autotile_textures;
        self.event_textures = event_textures;
        self.watch_event_sheets();
        self.events.map_id = map_id;
        // Edits queued on the map left must not land on the new one.
        self.events.world.map_chip_overwrites.clear();
        self.events.world.tileset_request = None;
        self.events.refresh_map_loop();
        self.events.reset_actors(&self.map.events);
        self.change_bgm(map_id);
        self.change_bgs(map_id);
        self.change_panorama(map_id);
        self.player.warp_to(at);
        self.recenter_camera();
        self.prefetch_scene();
        Ok(())
    }

    /// A transfer to the map already loaded: no reload,
    /// no actor reset, the pictures stay. The hero is placed, the camera
    /// recentred on it (a locked one too), and one map update runs. The party
    /// has no followers to re-seat yet.
    fn transfer_within_map(
        &mut self,
        at: HalfPoint,
        placement: Placement,
    ) -> Result<(), TransferError> {
        let size = (self.map.width, self.map.height);
        let at = placed(self.events.map_id, at, size, placement)?;
        self.player.warp_to(at);
        self.motion.transferred();
        self.events.update_map(&self.map.events);
        self.recenter_camera();
        Ok(())
    }

    /// Pins a locked camera on the hero again, after a transfer.
    pub(super) fn recenter_camera(&mut self) {
        self.follow_hero();
        let followed = (self.camera.x, self.camera.y);
        self.events.world.screen_scroll.recenter(followed);
        self.update_camera();
    }

    /// Switches to map `map_id`'s music unless it is already playing; a
    /// map that names no music keeps the current track.
    pub(super) fn change_bgm(&mut self, map_id: u32) {
        let Some(bgm) = self.events.world.start_map_bgm(map_id) else {
            return;
        };
        if self.mixer.bgm() != Some(&bgm) {
            self.mixer.play_bgm_now(self.audio.as_ref(), bgm);
        }
    }

    /// Applies map `map_id`'s background sound ([`wolf_core::map_bgs`]): a map that says "no
    /// change" leaves the channels alone, any other stops every channel but 0 and sets channel 0.
    pub(super) fn change_bgs(&mut self, map_id: u32) {
        for request in self.events.world.start_map_bgs(map_id) {
            self.mixer.request(self.audio.as_ref(), request);
        }
    }

    /// Centers the camera on the middle of the hero's tile, clamped to the map. With "Extend Map"
    /// on (and the map not zoomed) it is the widened view that is clamped, so the map's edges stick
    /// to the screen's edges instead of the nominal view's and no void shows outside a map big
    /// enough to fill the screen. An axis on which the map loops is never clamped, zoomed or not:
    /// the camera stays centered on the hero there, and the view past the edge wraps.
    pub(super) fn follow_hero(&mut self) {
        let tile = self.tile_size as f32;
        let (x, y) = self.player.render_position(tile);
        let (target_x, target_y) = (x + tile / 2.0, y + tile / 2.0);
        let (map_w, map_h) = (self.map.width as f32 * tile, self.map.height as f32 * tile);
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        let extended = self
            .extend_aspect
            .filter(|_| self.events.world.map_zoom.is_neutral())
            .map(|aspect| Camera2D::extended_size(aspect, nominal.0, nominal.1));
        let zoom = &self.events.world.map_zoom;
        let loops = self.events.map_loop;
        match extended {
            Some(extended) => self
                .camera
                .update_extended(target_x, target_y, map_w, map_h, extended, loops),
            // A map zoomed in keeps the part of the screen the zoom shows on the map, not the
            // whole screen (`follow_camera_zoomed`); the interpreter's camera follows it too.
            None if zoom.percent() > 100 => {
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::as_conversions,
                    reason = "map and screen sizes are a few thousand pixels, exact in i32"
                )]
                let (camera_x, camera_y) = wolf_core::screen::follow_camera_zoomed(
                    (target_x, target_y),
                    (nominal.0 as i32, nominal.1 as i32),
                    (map_w as i32, map_h as i32),
                    zoom.center(),
                    zoom.percent(),
                    loops,
                );
                self.camera.x = camera_x;
                self.camera.y = camera_y;
            }
            None => self.camera.update(target_x, target_y, map_w, map_h, loops),
        }
    }

    /// Centers the camera on the middle of the player's tile.
    pub(super) fn update_camera(&mut self) {
        self.follow_hero();
        // The scroll of command 281 moves it, or a lock pins it.
        let placed = self.events.world.screen_scroll.has_placed();
        if placed.0 || placed.1 {
            self.motion.camera_was_placed();
        }
        let scrolled = self
            .events
            .world
            .screen_scroll
            .camera((self.camera.x, self.camera.y));
        // The scroll never takes the view past the map's edges on an axis that does not wrap.
        let (x, y) = self.clamp_camera(scrolled);
        // A position the camera variables wrote was clamped when written.
        self.camera.x = if placed.0 { scrolled.0 } else { x };
        self.camera.y = if placed.1 { scrolled.1 } else { y };
    }

    /// `camera` (the nominal view's top-left) kept where the view the screen shows stays on the
    /// map, on each axis that does not wrap.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_possible_wrap,
        clippy::cast_precision_loss,
        clippy::as_conversions,
        reason = "map and screen sizes are a few thousand pixels, exact in i32 and f32"
    )]
    pub(super) fn clamp_camera(&self, camera: (f32, f32)) -> (f32, f32) {
        let nominal = (self.framebuffer.width, self.framebuffer.height);
        let extended = self
            .extend_aspect
            .filter(|_| self.events.world.map_zoom.is_neutral())
            .map(|aspect| Camera2D::extended_size(aspect, nominal.0, nominal.1))
            .unwrap_or(nominal);
        let tile = self.tile_size as i32;
        let margin = (
            (extended.0 as f32 - nominal.0 as f32) / 2.0,
            (extended.1 as f32 - nominal.1 as f32) / 2.0,
        );
        wolf_core::screen::clamp_scrolled_camera(
            camera,
            (extended.0 as i32, extended.1 as i32),
            (self.map.width as i32 * tile, self.map.height as i32 * tile),
            self.events.map_loop,
            margin,
        )
    }
}

/// The position a transfer to `at` takes on map `map_id` of `size` tiles under `placement`.
fn placed(
    map_id: u32,
    at: HalfPoint,
    (width, height): (u32, u32),
    placement: Placement,
) -> Result<HalfPoint, TransferError> {
    match placement {
        Placement::Unchecked => return Ok(at),
        Placement::Runtime => {
            if let Some(at) = runtime_position(at, width, height) {
                return Ok(at);
            }
        }
        Placement::Checked => {}
    }
    let (x, y) = (at.x.div_euclid(2), at.y.div_euclid(2));
    if tile_inside(x, width) && tile_inside(y, height) {
        Ok(at)
    } else {
        Err(TransferError::OutOfBounds { map_id, x, y })
    }
}

/// How a hero transfer takes a position off its map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Placement {
    /// The transfer fails with [`TransferError::OutOfBounds`].
    Checked,
    /// The position is taken as it is.
    Unchecked,
    /// Command 130's rule ([`runtime_position`]).
    Runtime,
}

/// Where the WOLF RPG runtime puts a hero that command 130 sends to `at`, in half tiles, on a
/// map of `width` by `height` tiles. Past the right or bottom edge, both coordinates are capped
/// at the map's size in tiles less one (a number compared as half tiles); a negative one is
/// kept. Each then takes the signed remainder of the map's size in half tiles. `None` for a map
/// without tiles.
pub(super) fn runtime_position(at: HalfPoint, width: u32, height: u32) -> Option<HalfPoint> {
    let width = i32::try_from(width).ok().filter(|&w| w > 0)?;
    let height = i32::try_from(height).ok().filter(|&h| h > 0)?;
    let past = at.x / 2 >= width || at.y / 2 >= height;
    let place = |pos: i32, len: i32| {
        let pos = if past { pos.min(len - 1) } else { pos };
        pos % len.saturating_mul(2)
    };
    Some(HalfPoint {
        x: place(at.x, width),
        y: place(at.y, height),
    })
}

/// Whether tile coordinate `pos` is on a map `len` tiles across. An
/// event-only controller map has no tiles (`len` 0) and only the origin to
/// put the hero on.
fn tile_inside(pos: i32, len: u32) -> bool {
    if len == 0 {
        pos == 0
    } else {
        u32::try_from(pos).is_ok_and(|pos| pos < len)
    }
}
