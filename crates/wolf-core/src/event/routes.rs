//! Move routes: starting them (now or at the next tick) and the world view the route
//! runner sees.

use super::*;
use crate::interpreter::cell_address;

impl EventRunner {
    /// Starts the routes command 201 queued ([`Self::start_move_routes`]) and refreshes the list
    /// of the characters running one, which the 201 and 202 waits that follow read.
    pub(super) fn start_routes_now(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        // A command 240 the event ran before the 201 already changes what the route collides with.
        let live_tileset = self.live_tileset(map);
        let live_map = live_tileset
            .as_ref()
            .map(|tileset| MapCollision::new(map.map, tileset));
        // A command 130 the event ran before the 201 puts the character where the route starts.
        self.apply_event_transfers(player, events);
        // So does a write to a map event's character variables (its position slide, facing).
        self.apply_event_writes(events);
        self.start_move_routes(player, events, live_map.as_ref().unwrap_or(map));
        let mut running = std::mem::take(&mut self.world.routes_running);
        self.routes_running_into(events, &mut running);
        self.world.routes_running = running;
        // A step the route just started shows to the commands after the 201 in this very pass.
        self.sync_hero_animation(player);
        self.sync_hero_variables(player);
    }

    /// Runs `run` on the runner's world with a [`RouteStarter`] that starts the routes command
    /// 201 queues in it. The caller takes the interpreters `run` resumes out of the runner
    /// first, so that the starter can borrow the runner; the world is taken out for the call
    /// (a kept stand-in takes its place, [`TickScratch::world`]) and swapped in while a route
    /// starts.
    pub(super) fn with_route_starter<R>(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        run: impl FnOnce(&mut EventWorld, RouteStarter<'_>) -> R,
    ) -> R {
        let mut world = self.scratch.world.take().unwrap_or_default();
        std::mem::swap(&mut world, &mut self.world);
        let result = run(&mut world, &mut |live: &mut EventWorld| {
            std::mem::swap(live, &mut self.world);
            self.start_routes_now(player, events, map);
            std::mem::swap(live, &mut self.world);
        });
        std::mem::swap(&mut world, &mut self.world);
        self.scratch.world = Some(world);
        result
    }

    /// Hands the routes of command 201 to their characters, each of which
    /// runs its first pass at once ([`EventActor::start_forced_route`]). A map event that is not on the map takes none.
    pub(super) fn start_move_routes(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        for request in std::mem::take(&mut self.world.move_routes) {
            match request.target {
                RouteTarget::Hero => self.step_hero(player, events, map, Some(request)),
                RouteTarget::Follower(k) => {
                    if k < FOLLOWER_COUNT {
                        self.step_follower(k, player, events, map, Some(request));
                    }
                }
                RouteTarget::Event(id) => {
                    if let Some(index) = events.iter().position(|event| event.id == id)
                        && index < self.actors.len()
                    {
                        self.move_actor(index, player, events, map, false, Some(request));
                    }
                }
            }
        }
    }
}

/// A character's [`RouteHost`] in the runner's world: variables resolve
/// for `scope` (a map event's self variables are its own) and, for a route a
/// common event issued, its common self variables ([`MoveRoute::common_event`]),
/// random values
/// come from the world's source, sprites from the system database, and
/// sound effects go to the runner's queue.
pub(super) struct RouteWorld<'a> {
    pub(super) variables: &'a mut VariableStore,
    pub(super) common_selves: &'a CommonSelves,
    pub(super) random: SharedRandom,
    pub(super) databases: &'a Databases,
    pub(super) sounds: &'a mut Vec<SoundEffect>,
    pub(super) scope: EventScope,
}

impl<'a> RouteWorld<'a> {
    pub(super) fn new(
        world: &'a mut EventWorld,
        sounds: &'a mut Vec<SoundEffect>,
        scope: EventScope,
    ) -> Self {
        let random = world.random();
        Self {
            variables: &mut world.variables,
            common_selves: &world.common_selves,
            random,
            databases: &world.databases,
            sounds,
            scope,
        }
    }
}

/// `SysDataBase` type "Character Sprites".
pub(super) const CHARACTER_SPRITE_TYPE: i32 = 8;

impl RouteHost for RouteWorld<'_> {
    fn random(&mut self) -> u32 {
        self.random.roll()
    }

    /// A database cell reads its number (0 when missing or a string).
    fn value(&self, raw: i32) -> i32 {
        if let Some((kind, cell)) = VarRef::decode(raw).database() {
            return match self.databases.get(kind, &cell_address(cell)) {
                Some(DbCell::Int(value)) => value,
                _ => 0,
            };
        }
        self.variables.get_int(self.scope, raw)
    }

    /// Common self variables are the issuing common event's own;
    /// [`VariableStore::get_int`] has none and reads them as 0.
    fn value_in(&self, raw: i32, common_event: Option<u32>) -> i32 {
        match (VarRef::decode(raw), common_event) {
            (VarRef::CommonSelf(n), Some(id)) => self.common_selves.get(id).map_or(0, |c| c.int(n)),
            (VarRef::OtherCommonSelf { common_event, slot }, _) => {
                self.common_selves.int(common_event, slot)
            }
            _ => self.value(raw),
        }
    }

    fn set_value(&mut self, raw: i32, value: i32) {
        self.variables.set_int(self.scope, raw, value);
    }

    /// The list row's file, volume and pitch, centered (Game.exe gets no
    /// pan from the route).
    fn play_sound(&mut self, row: i32) {
        if let Some((file, volume, pitch)) = list_entry(self.databases, SE_LIST_TYPE, row)
            && !file.is_empty()
        {
            self.sounds
                .push(SoundEffect::from_percents(file, volume, pitch, 0.0));
        }
    }

    fn character_sprite(&self, row: i32) -> Option<String> {
        let address = DbAddress {
            type_name: None,
            type_index: CHARACTER_SPRITE_TYPE,
            data_name: None,
            data_index: row,
            field_name: None,
            field_index: 0,
        };
        match self.databases.get(DbKind::System, &address)? {
            DbCell::Str(file) => Some(file),
            DbCell::Int(_) => None,
        }
    }
}
