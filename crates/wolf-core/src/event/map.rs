//! The runner's map state: erase and transfer requests, the actors of a map, the
//! restore after a load, the map information refresh, the tile passability and the camera.

use super::*;

impl EventRunner {
    /// Applies the erases command 173 asked for (Game.exe writes the event
    /// at once; nothing reads it before these are applied): a map event of
    /// the current map starts fading ([`EventActor::erase`]). A request for
    /// the running event's own map that is no longer shown is dropped. From
    /// Ver 3.692 ([`CompatProfile::erase_halts_move_route`]) the erase also stops the
    /// event's forced route.
    pub(super) fn apply_erase_requests(&mut self, events: &[WolfMapEvent]) {
        for request in std::mem::take(&mut self.world.erase_requests) {
            if request.map_id.is_some_and(|map| map != self.map_id) {
                continue;
            }
            if let Some(index) = events.iter().position(|event| event.id == request.event_id)
                && let Some(actor) = self.actors.get_mut(index)
            {
                actor.erase(request.frames);
                if self.compat.erase_halts_move_route {
                    actor.cancel_forced_route();
                }
            }
        }
    }

    /// Applies the moves command 130 asked for: the body of a map event of
    /// the current map goes to the half-tile position at once, at rest
    /// ([`EventActor::move_to`]); the event keeps its page's half-tile shift. A party
    /// follower asked for the same way is placed at rest facing as before
    /// ([`crate::Follower::warp_to`]).
    /// A request naming no event of the map, or a position outside
    /// `0..=MAX_EVENT_TRANSFER_UNITS` on either axis, is dropped.
    pub(super) fn apply_event_transfers(&mut self, player: &mut Player, events: &[WolfMapEvent]) {
        for request in std::mem::take(&mut self.world.follower_transfers) {
            let in_range = |value: i32| (0..=MAX_EVENT_TRANSFER_UNITS).contains(&value);
            if let Some(follower) = player.followers.get_mut(request.follower)
                && in_range(request.x)
                && in_range(request.y)
            {
                let facing = follower.facing;
                follower.warp_to(
                    HalfPoint {
                        x: request.x,
                        y: request.y,
                    },
                    facing,
                );
            }
        }
        for request in std::mem::take(&mut self.world.event_transfers) {
            let in_range = |value: i32| (0..=MAX_EVENT_TRANSFER_UNITS).contains(&value);
            if !in_range(request.x) || !in_range(request.y) {
                continue;
            }
            if let Some(index) = events.iter().position(|event| event.id == request.event_id)
                && let Some(actor) = self.actors.get_mut(index)
            {
                actor.move_to(HalfPoint {
                    x: request.x,
                    y: request.y,
                });
            }
        }
    }

    /// Places one actor per event of a newly loaded map at its map position,
    /// showing its active page, and stops the previous map's parallel
    /// events. The pictures attached to the previous map's events come off them
    /// (command 290 type 52); the party keeps theirs.
    pub fn reset_actors(&mut self, events: &[WolfMapEvent]) {
        self.world.pictures.attachments_mut().drop_map_events();
        self.world.map_event_names = events
            .iter()
            .map(|event| (event.id, event.name.as_str().to_owned()))
            .collect();
        self.place_actors(events);
        self.marks = vec![false; events.len()];
        self.parallel_events.clear();
        self.sync_actors(events);
    }

    /// The one map update a transfer to the map already loaded runs:
    /// the events show the page their conditions ask
    /// for. Nothing else is reloaded: erased events stay erased, parallel
    /// events keep running.
    pub fn update_map(&mut self, events: &[WolfMapEvent]) {
        self.sync_actors(events);
    }

    /// One actor per event at its map position, half a tile up / left as
    /// the page its conditions ask. The actors still held are the previous
    /// map's (or the same map's, when the count changed): an erase over
    /// there has no say here, so the page comes from the conditions alone
    /// ([`Self::shown_page_index`] is for the actors of the map shown).
    pub(super) fn place_actors(&mut self, events: &[WolfMapEvent]) {
        self.pages = MapEventPages::of_events(events);
        let map_id = self.map_id;
        let variables = &self.world.variables;
        let (speed_table, tile_size) = (self.event_speed_table, self.tile_size);
        let pattern_count = self.character_settings.pattern_count;
        self.actors = events
            .iter()
            .map(|event| {
                let mut actor = EventActor::new(event);
                actor.body.speed_table = speed_table;
                actor.body.pattern_count = pattern_count;
                actor.body.tile_size = tile_size;
                let page = active_page_index(event, variables, map_id)
                    .and_then(|index| event.pages.get(index));
                actor.place(page);
                actor
            })
            .collect();
    }

    /// Gives each actor its event's active page (pages switch with
    /// variables); a new page restarts the actor's route and settings.
    pub(super) fn sync_actors(&mut self, events: &[WolfMapEvent]) {
        if self.actors.len() != events.len() {
            self.place_actors(events);
        }
        if self.marks.len() != events.len() {
            self.marks = vec![false; events.len()];
        }
        let (speed_table, tile_size) = (self.event_speed_table, self.tile_size);
        let pattern_count = self.character_settings.pattern_count;
        for (i, event) in events.iter().enumerate() {
            let index = self.shown_page_index_at(i, event);
            if let Some(actor) = self.actors.get_mut(i) {
                actor.body.speed_table = speed_table;
                actor.body.pattern_count = pattern_count;
                actor.body.tile_size = tile_size;
                actor.show_page(index, index.and_then(|i| event.pages.get(i)));
            }
        }
    }

    /// Puts the map events back where a Game.exe save had them, by event ID
    /// (the hero's and unknown IDs are passed over): position, facing and, when
    /// it is not the page's own, the sheet drawn; an event saved erased
    /// stays erased ([`EventActor::restore_erased`]). Run once the map is loaded
    /// and its actors are placed ([`Self::reset_actors`]).
    pub fn restore_events(&mut self, saved: &[SavedEvent], events: &[WolfMapEvent]) {
        for saved in saved {
            let Ok(id) = u32::try_from(saved.id) else {
                continue;
            };
            let Some((index, event)) = events.iter().enumerate().find(|(_, event)| event.id == id)
            else {
                continue;
            };
            let Some(actor) = self.actors.get_mut(index) else {
                continue;
            };
            let page_graphic =
                actor
                    .page
                    .and_then(|page| event.pages.get(page))
                    .map_or("", |page| {
                        if page.graphic_tile_id >= 0 {
                            ""
                        } else {
                            page.graphic_name.as_str()
                        }
                    });
            // An event drawn with a map chip saves the chip's sheet name beside it, which is
            // no character sheet.
            let chip = saved.tile.is_some_and(|tile| tile >= 0);
            let sprite = (!chip && !saved.graphic.is_empty() && saved.graphic != page_graphic)
                .then(|| saved.graphic.clone());
            actor.restore(
                HalfPoint {
                    x: saved.position.0,
                    y: saved.position.1,
                },
                Direction::from_numpad(saved.direction),
                sprite,
            );
            if let Some(speed) = saved.move_speed {
                actor.move_speed = speed;
            }
            if let Some(index) = saved.route_index {
                actor.restore_route_index(index);
            }
            actor.height = saved.live.map_or(saved.height, |live| live.height);
            if let Some(forced) = &saved.forced_route {
                actor.restore_forced_route(forced.route.clone(), forced.index);
            }
            if saved.erased {
                actor.restore_erased();
            }
        }
    }

    /// Where event `index` (`event`) stands: its actor's tile, else its map
    /// position.
    pub fn event_position(&self, index: usize, event: &WolfMapEvent) -> (i32, i32) {
        self.actors.get(index).map_or((event.x, event.y), |actor| {
            (actor.body.tile_x, actor.body.tile_y)
        })
    }

    /// The map and its characters as command 124 reads them: the
    /// hero and each map event at Game.exe's position (the tile being
    /// stepped to during a step), with the page each event shows.
    ///
    /// Provisional: Game.exe brings the event's shown page up to date when
    /// field 12 reads it; the snapshot holds the page of
    /// this tick's sync, so a condition changed earlier in the same tick is
    /// not seen.
    ///
    /// Refills [`EventWorld::map_info`] in place: its lists keep their allocation from one
    /// tick to the next.
    ///
    /// `grid` is [`Self::map_grid`]'s for `collision`: a tick checks it once, as neither the
    /// map nor the tileset `collision` borrows can change while the tick runs.
    pub(super) fn refresh_map_info(
        &mut self,
        player: &Player,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
        grid: Arc<MapGrid>,
    ) {
        let size = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let tile_size = self.tile_size;
        // Before the snapshot is borrowed: the camera's writes may read it.
        let camera = self.camera_origin(player, collision);
        let screen = self.screen_size();
        let hero_position = Self::hero_position(player);
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "a tile size is a few dozen pixels, exact in f32"
        )]
        let tile_px = tile_size as f32;
        let info = &mut self.world.map_info;
        info.hero = CharacterInfo {
            position: hero_position,
            quarter_pixel: quarter_pixels(player.render_position(tile_px)),
            direction: numpad_digit(player.facing),
            event: None,
            lift: self.hero.lift(tile_size),
            pattern: i32::try_from(player.animation_column()).unwrap_or(1),
            moving: player.is_moving,
            motion: player.motion,
            move_speed: self.hero.move_speed,
            shadow: 0,
            tile_tag: i32::from(collision.tile_tag(hero_position.x, hero_position.y)),
            solid: false,
            shake: self.hero.effects.offset(),
            opacity: self.hero.opacity,
            opacity_offset: self.hero.effects.opacity_offset(),
            sheet: party_sheet(self.world.party.leader(), self.character_settings),
            full_hitbox: self.hero_full_hitbox,
            direction_fixed: self.hero.has_option(page_options::FIXED_DIRECTION),
            above_characters: self.hero.has_option(page_options::ABOVE_CHARACTERS),
        };
        refresh_route(&mut info.hero_route, self.hero.saved_route());
        info.followers.clear();
        info.followers
            .extend(player.followers.iter().map(|follower| FollowerPlace {
                position: if follower.is_moving {
                    follower.target_position()
                } else {
                    follower.position()
                },
                direction: numpad_digit(follower.facing),
            }));
        info.follower_characters.clear();
        let move_speed = self.hero.move_speed;
        let settings = self.character_settings;
        let party = &self.world.party;
        info.follower_characters.extend(
            player
                .followers
                .iter()
                .zip(&self.follower_actors)
                .enumerate()
                .map(|(k, (follower, actor))| {
                    let position = if follower.is_moving {
                        follower.target_position()
                    } else {
                        follower.position()
                    };
                    CharacterInfo {
                        position,
                        quarter_pixel: quarter_pixels(follower.render_position(tile_px)),
                        direction: numpad_digit(follower.facing),
                        event: None,
                        lift: 0,
                        pattern: i32::try_from(follower.animation_column()).unwrap_or(1),
                        moving: follower.is_moving,
                        motion: follower.motion,
                        move_speed,
                        shadow: 0,
                        tile_tag: i32::from(collision.tile_tag(position.x, position.y)),
                        solid: false,
                        shake: actor.effects.offset(),
                        opacity: actor.opacity,
                        opacity_offset: actor.effects.opacity_offset(),
                        sheet: party_sheet(party.sprite(k.saturating_add(1)), settings),
                        full_hitbox: actor.has_option(page_options::HITBOX_1X1),
                        direction_fixed: actor.has_option(page_options::FIXED_DIRECTION),
                        above_characters: actor.has_option(page_options::ABOVE_CHARACTERS),
                    }
                }),
        );
        self.refresh_event_lists(events, collision, (tile_size, tile_px));
        let info = &mut self.world.map_info;
        info.map_id = self.map_id;
        info.size = (size(collision.map.width), size(collision.map.height));
        info.pages.clone_from(&self.pages);
        info.tile_size = tile_size;
        info.camera = camera;
        info.screen = screen;
        info.grid = grid;
        // Overwrites made earlier in this tick (by the map events) are not in
        // the host's map yet: they stay visible to the commands that follow.
        replay_overwrites(&mut info.grid, &self.world.map_chip_overwrites);
        info.hero_full_hitbox = self.hero_full_hitbox;
        info.map_loop = self.map_loop;
        info.show_shadows(&self.world.variables.drawn_shadows);
        info.compat = self.compat;
        self.refresh_masked_characters(events);
        self.refresh_event_fields(events);
    }

    /// The map events' graphics, characters and looks in [`EventWorld::map_info`], refilled in
    /// place.
    fn refresh_event_lists(
        &mut self,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
        (tile_size, tile_px): (i32, f32),
    ) {
        let eight_directions = self.character_settings.diagonal_sprites;
        let info = &mut self.world.map_info;
        let characters = self.actors.len().min(events.len());
        info.graphics.resize_with(characters, String::new);
        for ((graphic, actor), event) in info.graphics.iter_mut().zip(&self.actors).zip(events) {
            let name = actor.sprite.as_deref().unwrap_or_else(|| {
                actor
                    .page
                    .and_then(|i| event.pages.get(i))
                    // A tile graphic has no file name.
                    .filter(|page| page.graphic_tile_id < 0)
                    .map_or("", |page| page.graphic_name.as_str())
            });
            graphic.clear();
            graphic.push_str(name);
        }
        info.tile_graphics.clear();
        info.tile_graphics
            .extend(self.actors.iter().zip(events).map(|(actor, event)| {
                actor
                    .page
                    .filter(|_| actor.sprite.is_none())
                    .and_then(|i| event.pages.get(i))
                    .map_or(-1, |page| page.graphic_tile_id.max(-1))
            }));
        info.events.clear();
        info.events
            .extend(self.actors.iter().zip(events).map(|(actor, event)| {
                event_character_info(
                    actor,
                    event,
                    collision,
                    (tile_size, tile_px),
                    eight_directions,
                )
            }));
        info.event_routes.resize_with(self.actors.len(), || None);
        for (kept, actor) in info.event_routes.iter_mut().zip(&self.actors) {
            refresh_route(kept, actor.saved_route());
        }
        info.looks.clear();
        info.looks.extend(self.actors.iter().map(|actor| LiveEvent {
            page: actor.page,
            options: actor.options,
            animation_frequency: actor.animation_frequency,
            move_speed: actor.move_speed,
            move_frequency: actor.move_frequency,
            opacity: actor.opacity,
            pattern: actor.pattern,
            height: actor.height,
            erased: actor.is_erased(),
            route_index: Some(actor.route_index()),
        }));
    }

    /// The events' own character variables (`9190000 + f`, `9100000 + 10 * e + f`): they read
    /// the same positions as [`EventWorld::map_info`]; a common event measuring its caller's
    /// distance to the hero needs them.
    fn refresh_event_fields(&mut self, events: &[WolfMapEvent]) {
        self.refresh_event_sprites(events);
        let fields = &mut self.world.variables.event_fields;
        fields.clear();
        fields.extend(self.actors.iter().zip(events).map(|(actor, event)| {
            let position = actor.position();
            let fields = HeroFields {
                tile: (
                    position.x.div_euclid(UNITS_PER_TILE),
                    position.y.div_euclid(UNITS_PER_TILE),
                ),
                position: (position.x, position.y),
                height: actor.height,
                drawn_position: (position.x, position.y),
                facing: i32::from(numpad_digit(actor.body.facing)),
                pixel: actor.body.pixel,
                shadow: i32::from(actor.shadow),
            };
            (event.id, fields)
        }));
    }

    /// The sheet names character field 9 reads, from [`EventWorld::map_info`]. Runs every
    /// tick, so a name is only written when it differs.
    fn refresh_event_sprites(&mut self, events: &[WolfMapEvent]) {
        let names = &self.world.map_info.graphics;
        let sprites = &mut self.world.variables.event_sprites;
        for (event, name) in events.iter().zip(names) {
            match sprites.get_mut(&event.id) {
                Some(kept) if kept != name => kept.clone_from(name),
                Some(_) => {}
                None => {
                    sprites.insert(event.id, name.clone());
                }
            }
        }
        // More entries than events: some are left from another map.
        let shown = events.get(..names.len()).unwrap_or(events);
        if sprites.len() > shown.len() {
            sprites.retain(|&id, _| shown.iter().any(|event| event.id == id));
        }
    }

    /// Starts the passability flags of command 240 from `collision`'s tileset
    /// when the runner holds none for it (the host rebases them whenever it
    /// loads a tileset), and gives the command the game's version.
    pub(super) fn sync_tile_passability(&mut self, collision: &MapCollision<'_>) {
        let flags = &collision.tileset.passability_flags;
        let passability = &mut self.world.tile_passability;
        passability.set_compat(self.compat);
        if passability.needs_rebase(flags.len()) {
            passability.rebase(flags, collision.tileset.auto_tile_files.len());
        }
    }

    /// The tileset of `collision` with the passability flags command 240 left,
    /// when they are not the ones it holds: what the rest of the tick has to
    /// collide with, since the host copies them into its tileset only after
    /// the tick.
    pub(super) fn live_tileset(&self, collision: &MapCollision<'_>) -> Option<WolfTileSet> {
        let live = self.world.tile_passability.live();
        if live.len() != collision.tileset.passability_flags.len()
            || live == collision.tileset.passability_flags.as_slice()
        {
            return None;
        }
        let mut tileset = collision.tileset.clone();
        tileset.passability_flags.copy_from_slice(live);
        Some(tileset)
    }

    /// The tiles of `collision`'s map, kept while its size and tile IDs stay
    /// the same (a map edit or a new map rebuilds them).
    pub(super) fn map_grid(&mut self, collision: &MapCollision<'_>) -> Arc<MapGrid> {
        let map = collision.map;
        let size = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        if self.grid.size != (size(map.width), size(map.height))
            || usize::try_from(map.layer_count) != Ok(self.grid.layers)
            || self.grid.tiles != map.tiles
            || !collision.is_tileset_of(&self.grid)
        {
            self.grid = Arc::new(collision.grid());
        }
        Arc::clone(&self.grid)
    }

    /// The visible screen's size in pixels (system variables 116 / 117, the
    /// default while a game has set none).
    pub(super) fn screen_size(&self) -> (i32, i32) {
        self.world.variables.screen_size()
    }

    /// The camera's top-left corner on the map, in pixels: the screen
    /// centered on the hero, kept on the map on each axis that does not wrap
    /// ([`Self::map_loop`]), and shifted by the scroll of command 281 (pinned
    /// where a lock found it).
    pub(super) fn camera_origin(
        &mut self,
        player: &Player,
        collision: &MapCollision<'_>,
    ) -> (i32, i32) {
        let tile = self.tile_size;
        self.apply_camera_writes();
        let screen = self.screen_size();
        #[allow(
            clippy::cast_precision_loss,
            clippy::as_conversions,
            reason = "a tile size is a few dozen pixels, exact in f32"
        )]
        let tile_px = tile as f32;
        let (x, y) = player.render_position(tile_px);
        let map = |n: u32| i32::try_from(n).unwrap_or(i32::MAX).saturating_mul(tile);
        let map_size = (map(collision.map.width), map(collision.map.height));
        let followed = follow_camera_zoomed(
            (x + tile_px / 2.0, y + tile_px / 2.0),
            screen,
            map_size,
            self.world.map_zoom.center(),
            self.world.map_zoom.percent(),
            self.map_loop,
        );
        self.world
            .screen_scroll
            .set_space(scroll_space(followed, screen, map_size, self.map_loop));
        let placed = self.world.screen_scroll.has_placed();
        let scrolled = self.world.screen_scroll.camera(followed);
        // A position the camera variables wrote was clamped when written (its own limits).
        let (clamped_x, clamped_y) = crate::screen::clamp_scrolled_camera(
            scrolled,
            screen,
            map_size,
            self.map_loop,
            (0.0, 0.0),
        );
        let x = if placed.0 { scrolled.0 } else { clamped_x };
        let y = if placed.1 { scrolled.1 } else { clamped_y };
        #[allow(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "a float to int `as` saturates, which is the intended clamp of an absurd camera position"
        )]
        let camera = (x as i32, y as i32);
        self.world.variables.camera = camera;
        self.world.pictures.set_camera(camera);
        self.world.variables.camera_space = CameraSpace {
            map: map_size,
            screen,
            tile,
        };
        camera
    }

    /// Hands the camera positions events wrote to system variables 104 / 105
    /// (clamped when written) to the screen scroll.
    pub(super) fn apply_camera_writes(&mut self) {
        for write in self.world.variables.take_camera_writes() {
            self.world.screen_scroll.place_camera(write);
        }
    }
}

/// What the screen scroll is bounded by: the map and nominal view in pixels, the axes that wrap,
/// and the hero-following camera it shifts from (rounded to the pixel).
fn scroll_space(
    followed: (f32, f32),
    view: (i32, i32),
    map: (i32, i32),
    loops: (bool, bool),
) -> ScrollSpace {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float to int `as` saturates, which is the intended rounding of the camera"
    )]
    let followed = (followed.0.round() as i32, followed.1.round() as i32);
    ScrollSpace {
        view,
        map,
        loops,
        followed,
    }
}

/// Keeps `kept` as the route a save writes for a character on `now`: the route is copied only
/// when it is another one, its index every time.
fn refresh_route(
    kept: &mut Option<crate::save::SavedRoute>,
    now: Option<(&wolf_parsers::MovementRoute, usize)>,
) {
    match (kept.as_mut(), now) {
        (Some(kept), Some((route, index))) if kept.route == *route => kept.index = index,
        (_, now) => {
            *kept = now.map(|(route, index)| crate::save::SavedRoute {
                route: route.clone(),
                index,
            });
        }
    }
}

/// What a party character with sheet file `file` is drawn from.
fn party_sheet(file: &str, settings: CharacterSettings) -> DrawnSheet {
    if file.is_empty() {
        DrawnSheet::None
    } else {
        DrawnSheet::Sheet {
            patterns: settings.pattern_count,
            eight_directions: settings.diagonal_sprites,
        }
    }
}
