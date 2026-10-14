//! Map event pages, start conditions (action key, player touch, autorun,
//! parallel process) and the per-tick driver that runs triggered events,
//! autorun and parallel common events, and locks player movement meanwhile.

use std::rc::Rc;

use wolf_parsers::map::{WolfEventPage, WolfMapEvent, page_options};

use crate::actor::{EventActor, RouteContext, RouteTarget};
use crate::collision::{MapCollision, WithOccupants};
use crate::common_event::{CommonEventDef, Trigger};
use crate::input::InputSnapshot;
use crate::interpreter::{
    ControlInput, EventInterpreter, EventWorld, InterpreterSignal, UnsupportedCommand,
};
use crate::parallel::{ParallelCommonEvents, ParallelMapEvents, ParallelPage, trigger_scope};
use crate::player::Player;
use crate::variables::{Comparison, EventScope, VariableStore};

/// `trigger_type` of events started by the confirm button.
pub const TRIGGER_ACTION_KEY: u8 = 0;
/// `trigger_type` of events that run as the main event while their page
/// is shown ("Autorun").
pub const TRIGGER_AUTORUN: u8 = 1;
/// `trigger_type` of events that run beside the main event while their page
/// is shown ("Parallel Process").
pub const TRIGGER_PARALLEL: u8 = 2;
/// `trigger_type` of events started by the player touching them.
pub const TRIGGER_PLAYER_TOUCH: u8 = 3;

/// Map ID used for self variables while the current map's ID is unknown.
pub const UNKNOWN_MAP_ID: u32 = u32::MAX;

/// System variable 13, "Event Active? (1: Yes)" (`Editor.Lang.SystemValue`):
/// 1 while the main event runs. Sample Game CE 126 ignores the menu key
/// while it is set.
pub const SYSTEM_EVENT_ACTIVE: i32 = 9_000_013;

/// Low nibble of a page condition operator: the condition is in use.
const CONDITION_ENABLED_MASK: u8 = 0x0F;
/// Page-condition references to this event's self variables `0..10`, as some
/// pages store them (Sample Game "Edy" and the town "Chest" test `1000000`
/// for the self variable 0 their commands set through `1100000`).
const PAGE_SELF_VARIABLE_ALIASES: std::ops::Range<i32> = 1_000_000..1_000_010;
/// Offset from such an alias to the `1100000 + n` self variable reference.
const PAGE_SELF_VARIABLE_OFFSET: i32 = 100_000;

/// True if every start condition of `page` holds for `scope`'s event.
///
/// Each of the 4 conditions compares variable `condition_variables[i]` with
/// the literal `condition_values[i]`. Operator byte: low nibble non-zero when
/// in use (`0x21`; `0x20` unused), high nibble the comparison (codes of
/// [`Comparison`]: every Sample Game page uses `2`, `==`). Unknown
/// comparisons fail.
pub fn page_conditions_hold(page: &WolfEventPage, vars: &VariableStore, scope: EventScope) -> bool {
    (0..4).all(|i| {
        let operator = page.condition_operators[i];
        if operator & CONDITION_ENABLED_MASK == 0 {
            return true;
        }
        let Some(comparison) = Comparison::from_code(i32::from(operator >> 4)) else {
            return false;
        };
        let mut variable = page.condition_variables[i];
        if PAGE_SELF_VARIABLE_ALIASES.contains(&variable) {
            variable += PAGE_SELF_VARIABLE_OFFSET;
        }
        comparison.holds(vars.get_int(scope, variable), page.condition_values[i])
    })
}

/// Index of the page `event` shows on map `map_id`: the highest whose start
/// conditions all hold, or `None` (the event is hidden and inert).
pub fn active_page_index(event: &WolfMapEvent, vars: &VariableStore, map_id: u32) -> Option<usize> {
    let scope = EventScope {
        map_id,
        event_id: event.id,
    };
    (0..event.pages.len())
        .rev()
        .find(|&i| page_conditions_hold(&event.pages[i], vars, scope))
}

/// True if tile `(x, y)` lies in the contact area of `event` shown as `page`:
/// the event's tile, extended by `contact_width / 2` tiles left and right and
/// `contact_height / 2` up and down (integer halves).
///
/// Centered halves fit every range-extended event in the Sample Game: width 3
/// spans the 3-tile Dungeon exit corridor, width 4 the 5-tile gap of
/// `SampleMapB`'s exit, and "Field Guy"'s 4 x 4 the 5 x 5 field around him.
pub fn contact_area_contains(event: &WolfMapEvent, page: &WolfEventPage, x: i32, y: i32) -> bool {
    contact_area_contains_at((event.x, event.y), page, x, y)
}

/// [`contact_area_contains`] for an event standing on `center`.
pub fn contact_area_contains_at(center: (i32, i32), page: &WolfEventPage, x: i32, y: i32) -> bool {
    let within = |center: i32, extent: u8, pos: i32| {
        (i64::from(pos) - i64::from(center)).abs() <= i64::from(extent / 2)
    };
    within(center.0, page.contact_width, x) && within(center.1, page.contact_height, y)
}

/// Starts map events from player input and runs them, with the variables,
/// databases and common events they use ([`EventWorld`]), beside the
/// parallel common events.
///
/// Each [`Self::tick`] runs Game.exe's map frame in order: the map's zoom and the map events with a parallel page, the
/// hero's step, the main event, the parallel common events, then the
/// hero's input. Map events start as the main event by trigger:
/// - autorun (confirmed): see [`Self::find_autorun_event`];
/// - parallel process (confirmed): see [`ParallelMapEvents`];
/// - action key: confirm pressed (not held from an earlier tick) while the
///   player is at rest marks the events on its tile and the first on the
///   tile it faces;
/// - player touch: the player arrives on a tile in an event's contact area,
///   or tries to step into one and is blocked (an area can cover tiles the
///   player cannot enter, like "Field Guy"'s field), which marks it.
///
/// Marked events start on a later tick, the first in map order first
/// ([`Self::find_marked_event`]).
#[derive(Debug, Clone, PartialEq)]
pub struct EventRunner {
    pub interpreter: EventInterpreter,
    pub world: EventWorld,
    /// The current map's ID, which scopes self variables.
    pub map_id: u32,
    /// Live state of each map event, in map event order; rebuilt by
    /// [`Self::reset_actors`] and whenever the event list changes length.
    pub actors: Vec<EventActor>,
    /// The parallel common events, run before the main event each tick.
    pub parallel: ParallelCommonEvents,
    /// The map events whose active page runs in parallel, run before the
    /// parallel common events each tick.
    pub parallel_events: ParallelMapEvents,
    /// The hero's route settings and forced route (command 201); the
    /// player is its body while a forced route runs.
    pub hero: EventActor,
    /// Start marks (Game.exe's), one per map event in map order:
    /// set by the hero's action-key and touch checks, cleared when the
    /// event starts as the main event.
    marks: Vec<bool>,
    /// Buttons of the previous tick, so a held button is one press.
    previous: InputSnapshot,
}

impl Default for EventRunner {
    fn default() -> Self {
        Self {
            interpreter: EventInterpreter::new(),
            world: EventWorld::default(),
            map_id: UNKNOWN_MAP_ID,
            actors: Vec::new(),
            parallel: ParallelCommonEvents::new(),
            parallel_events: ParallelMapEvents::new(),
            hero: EventActor::hero(),
            marks: Vec::new(),
            previous: InputSnapshot::default(),
        }
    }
}

impl EventRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// True while an event runs; the player does not move meanwhile.
    pub fn is_busy(&self) -> bool {
        self.interpreter.is_running()
    }

    /// The message shown by the running event, if any.
    pub fn message(&self) -> Option<&str> {
        self.interpreter.message()
    }

    /// The sound effects requested since the last call: the main event's,
    /// then the parallel map events', then the parallel common events'.
    pub fn take_sounds(&mut self) -> Vec<crate::audio::SoundEffect> {
        let mut sounds = self.interpreter.take_sounds();
        sounds.extend(self.parallel_events.take_sounds());
        sounds.extend(self.parallel.take_sounds());
        sounds
    }

    /// The commands skipped since the last call: the main event's, then the
    /// parallel map events', then the parallel common events'.
    pub fn take_unsupported(&mut self) -> Vec<UnsupportedCommand> {
        let mut skipped = self.interpreter.take_unsupported();
        skipped.extend(self.parallel_events.take_unsupported());
        skipped.extend(self.parallel.take_unsupported());
        skipped
    }

    /// The page `event` currently shows, if any.
    pub fn active_page<'e>(&self, event: &'e WolfMapEvent) -> Option<&'e WolfEventPage> {
        event.pages.get(active_page_index(
            event,
            &self.world.variables,
            self.map_id,
        )?)
    }

    /// Places one actor per event of a newly loaded map at its map position,
    /// showing its active page, and stops the previous map's parallel
    /// events.
    pub fn reset_actors(&mut self, events: &[WolfMapEvent]) {
        self.actors = events.iter().map(EventActor::new).collect();
        self.marks = vec![false; events.len()];
        self.parallel_events.clear();
        self.sync_actors(events);
    }

    /// Gives each actor its event's active page (pages switch with
    /// variables); a new page restarts the actor's route and settings.
    fn sync_actors(&mut self, events: &[WolfMapEvent]) {
        if self.actors.len() != events.len() {
            self.actors = events.iter().map(EventActor::new).collect();
        }
        if self.marks.len() != events.len() {
            self.marks = vec![false; events.len()];
        }
        for (actor, event) in self.actors.iter_mut().zip(events) {
            let index = active_page_index(event, &self.world.variables, self.map_id);
            actor.show_page(index, index.and_then(|i| event.pages.get(i)));
        }
    }

    /// Where event `index` (`event`) stands: its actor's tile, else its map
    /// position.
    pub fn event_position(&self, index: usize, event: &WolfMapEvent) -> (i32, i32) {
        self.actors.get(index).map_or((event.x, event.y), |actor| {
            (actor.body.tile_x, actor.body.tile_y)
        })
    }

    /// Index of the first event whose active page has trigger `trigger_type`
    /// and a contact area containing `(x, y)`.
    pub fn find_event_at(
        &self,
        events: &[WolfMapEvent],
        trigger_type: u8,
        x: i32,
        y: i32,
    ) -> Option<usize> {
        self.events_at(events, trigger_type, x, y).next()
    }

    /// Indices, in map order, of the events whose active page has trigger
    /// `trigger_type` and a contact area containing `(x, y)`.
    fn events_at<'s>(
        &'s self,
        events: &'s [WolfMapEvent],
        trigger_type: u8,
        x: i32,
        y: i32,
    ) -> impl Iterator<Item = usize> + 's {
        events
            .iter()
            .enumerate()
            .filter(move |&(index, event)| {
                self.active_page(event).is_some_and(|page| {
                    page.trigger_type == trigger_type
                        && contact_area_contains_at(self.event_position(index, event), page, x, y)
                })
            })
            .map(|(index, _)| index)
    }

    /// Marks every event whose active page has trigger `trigger_type` and a
    /// contact area containing `(x, y)` to start when the main event is
    /// free.
    fn mark_events_at(&mut self, events: &[WolfMapEvent], trigger_type: u8, x: i32, y: i32) {
        let hits: Vec<usize> = self.events_at(events, trigger_type, x, y).collect();
        for index in hits {
            self.mark(index);
        }
    }

    fn mark(&mut self, index: usize) {
        if let Some(mark) = self.marks.get_mut(index) {
            *mark = true;
        }
    }

    /// Index of the first event, in map order, that the main event starts
    /// when it is free: one the hero marked (action key, player touch) or
    /// one whose active page has the autorun trigger. Marks compete by map order alone, so an autorun event
    /// further down the list waits for a touched one.
    pub fn find_marked_event(&self, events: &[WolfMapEvent]) -> Option<usize> {
        events.iter().enumerate().position(|(index, event)| {
            self.marks.get(index).copied().unwrap_or(false)
                || self
                    .active_page(event)
                    .is_some_and(|page| page.trigger_type == TRIGGER_AUTORUN)
        })
    }

    /// Index of the first event, in map order, whose active page has the
    /// autorun trigger: the one the main event starts when it is free,
    /// before any autorun common event.
    ///
    /// Confirmed in Game.exe: each frame an event whose page has trigger 1 (and
    /// a command list, which always holds at least the end marker Game.exe
    /// appends on a page switch) is marked to start
    /// (also at the page switch); when the
    /// main event is free, the original starts the first marked event by map
    /// index with its active page, and only if none is marked
    /// the first autorun common event whose condition holds. An autorun
    /// event's mark is not cleared when it starts, so it starts again each
    /// time it ends while its page is shown. Events being erased are skipped (erasing is not modelled). The hero's
    /// action-key and touch marks compete with these by map order, see
    /// [`Self::find_marked_event`].
    pub fn find_autorun_event(&self, events: &[WolfMapEvent]) -> Option<usize> {
        events.iter().position(|event| {
            self.active_page(event)
                .is_some_and(|page| page.trigger_type == TRIGGER_AUTORUN)
        })
    }

    /// The pages with the parallel trigger shown on the map, in map order.
    fn parallel_pages<'e>(&self, events: &'e [WolfMapEvent]) -> Vec<ParallelPage<'e>> {
        events
            .iter()
            .filter_map(|event| {
                let index = active_page_index(event, &self.world.variables, self.map_id)?;
                let page = event.pages.get(index)?;
                (page.trigger_type == TRIGGER_PARALLEL).then_some(ParallelPage {
                    event_id: event.id,
                    page: index,
                    commands: &page.commands,
                })
            })
            .collect()
    }

    /// The action-key event the player interacts with: the one on the tile it
    /// faces, else one on its own tile. (The runner marks both; the first
    /// marked in map order starts, see [`Self::find_marked_event`].)
    pub fn find_action_event(&self, events: &[WolfMapEvent], player: &Player) -> Option<usize> {
        let (x, y) = (player.tile_x, player.tile_y);
        let (dx, dy) = player.facing.to_delta();
        self.find_event_at(
            events,
            TRIGGER_ACTION_KEY,
            x.saturating_add(dx),
            y.saturating_add(dy),
        )
        .or_else(|| self.find_event_at(events, TRIGGER_ACTION_KEY, x, y))
    }

    /// Advances one 60 Hz tick. Returns the main event's signal, if any, or
    /// else a parallel common event's map transfer; on
    /// [`InterpreterSignal::MapTransfer`] the host moves the player (and sets
    /// [`Self::map_id`]), and the event resumes on the next tick.
    ///
    /// Order, as Game.exe's map frame runs it for an adjusted version of
    /// 231 or more:
    /// 1. system variable 13 is set from the main event; the map's zoom
    ///    advances and the map events with a parallel page run, in map
    ///    order (the map update);
    /// 2. the hero's movement half ([`Self::move_hero`], (0, 1)`);
    /// 3. the main event ([`Self::run_main_event`]);
    /// 4. the parallel common events (list; each
    ///    sees the tick's presses);
    /// 5. routes events gave (command 201) start, then the hero's input half
    ///    ([`Self::steer_hero`], (1, 0)`);
    /// 6. map events move along their routes, also while an event runs;
    ///    pictures advance ([`crate::picture::Pictures::tick`]), so a move
    ///    started this tick takes its first step this tick; then the screen
    ///    tone and flash.
    pub fn tick(
        &mut self,
        player: &mut Player,
        input: &InputSnapshot,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        self.sync_actors(events);
        self.world.leader_tile = (player.tile_x, player.tile_y);
        let control = ControlInput::between(input, &self.previous);
        self.previous = *input;
        let active = i32::from(self.interpreter.is_running());
        let scope = trigger_scope(self.map_id);
        self.world
            .variables
            .set_int(scope, SYSTEM_EVENT_ACTIVE, active);
        self.world.map_zoom.tick();
        let pages = self.parallel_pages(events);
        let map_parallel = self
            .parallel_events
            .tick(&pages, control, &mut self.world, self.map_id);
        self.move_hero(player, events, collision);
        self.world.leader_tile = (player.tile_x, player.tile_y);
        self.world.routes_running = self.routes_running(events);
        let was_running = self.interpreter.is_running();
        let signal = self.run_main_event(control, events);
        let common_parallel = self.parallel.tick(control, &mut self.world, self.map_id);
        let background = map_parallel.or(common_parallel);
        self.start_move_routes(events);
        // Provisional (not confirmed: when Game.exe clears the main
        // interpreter's list after its last command, and
        // whether starts the next event in the same frame): the
        // hero is held while an event is waiting to start, and the confirm
        // press of a tick that ran the main event is not an action-key press.
        let busy = self.main_event_pending(events);
        let main_ran = was_running || signal.is_some() || self.interpreter.is_running();
        let control = if main_ran {
            ControlInput::NONE
        } else {
            control
        };
        self.steer_hero(player, busy, control, input, events, collision);
        self.tick_actors(player, events, collision);
        self.world.routes_running = self.routes_running(events);
        self.world.pictures.tick();
        self.world.screen_tone.tick();
        match signal {
            Some(InterpreterSignal::MapTransfer { .. }) => signal,
            _ => background.or(signal),
        }
    }

    /// Runs the main event, or starts one: the first marked or autorun map
    /// event in map order ([`Self::find_marked_event`]), else an autorun
    /// common event. A started event's mark is cleared.
    fn run_main_event(
        &mut self,
        control: ControlInput,
        events: &[WolfMapEvent],
    ) -> Option<InterpreterSignal> {
        if self.interpreter.is_running() {
            return self.interpreter.resume(control, &mut self.world);
        }
        if let Some(index) = self.find_marked_event(events) {
            if let Some(mark) = self.marks.get_mut(index) {
                *mark = false;
            }
            return self.start(events.get(index)?);
        }
        self.start_autorun().flatten()
    }

    /// The hero's movement half (Game.exe (0, 1)`, before the main
    /// event): a step under way advances, also while an event runs
    /// (has no such check), or the hero follows its forced route;
    /// a hero that arrives on a tile while no event runs marks the
    /// player-touch events whose area holds it (with trigger 3).
    fn move_hero(&mut self, player: &mut Player, events: &[WolfMapEvent], map: &MapCollision<'_>) {
        let (was_moving, from) = (player.is_moving, (player.tile_x, player.tile_y));
        if self.hero.has_forced_route() {
            self.tick_hero(player, events, map);
        } else {
            player.advance_step();
        }
        let arrived = was_moving && (player.tile_x, player.tile_y) != from;
        if arrived && !self.interpreter.is_running() {
            self.mark_events_at(events, TRIGGER_PLAYER_TOUCH, player.tile_x, player.tile_y);
        }
    }

    /// The hero's input half (Game.exe (1, 0)`, after the main
    /// event and the parallel common events). Only a hero at rest,
    /// with no main event (system variable 13; `busy`: one runs
    /// or waits to start) and no forced route takes input:
    /// - a held direction starts a step; one blocked straight ahead marks
    ///   the player-touch events whose area holds the tile it runs into;
    /// - then, if the hero is still at rest, a confirm press marks the
    ///   action-key events (see [`Self::mark_action_events`]).
    ///
    /// The marked events start on the next tick, when the main event is
    /// free; a step started here takes its first step on the next tick too.
    fn steer_hero(
        &mut self,
        player: &mut Player,
        busy: bool,
        control: ControlInput,
        input: &InputSnapshot,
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
        let occupied = self.solid_event_tiles(events);
        let world = WithOccupants {
            world: map,
            occupied: &occupied,
        };
        if let Some((x, y)) = player.walk(input, &world) {
            self.mark_events_at(events, TRIGGER_PLAYER_TOUCH, x, y);
        }
        if control.pressed.action && !player.is_moving {
            self.mark_action_events(events, player);
        }
    }

    /// Game.exe's action-key check (then): every
    /// action-key event whose area holds the hero's own tile, and the first,
    /// in map order, whose area holds the tile it faces. Not modelled: the
    /// counter tile reach (one tile further).
    fn mark_action_events(&mut self, events: &[WolfMapEvent], player: &Player) {
        let (x, y) = (player.tile_x, player.tile_y);
        self.mark_events_at(events, TRIGGER_ACTION_KEY, x, y);
        let (dx, dy) = player.facing.to_delta();
        let faced = (x.saturating_add(dx), y.saturating_add(dy));
        if let Some(index) = self.find_event_at(events, TRIGGER_ACTION_KEY, faced.0, faced.1) {
            self.mark(index);
        }
    }

    /// Advances every actor whose event shows a page, each blocked by the
    /// map, the player (its tile and step target) and the other solid
    /// actors.
    fn tick_actors(&mut self, player: &Player, events: &[WolfMapEvent], map: &MapCollision<'_>) {
        let leader = (player.tile_x, player.tile_y);
        for index in 0..self.actors.len().min(events.len()) {
            let Some(page) = self.active_page(&events[index]) else {
                continue;
            };
            let mut occupied = self.solid_tiles(events, Some(index));
            occupied.push(leader);
            occupied.push((player.target_x, player.target_y));
            let world = WithOccupants {
                world: map,
                occupied: &occupied,
            };
            let context = RouteContext {
                map,
                world: &world,
                leader,
            };
            self.actors[index].tick(page, &context);
        }
    }

    /// Hands the routes of command 201 to their characters. A map event
    /// that is not on the map takes none.
    fn start_move_routes(&mut self, events: &[WolfMapEvent]) {
        for request in std::mem::take(&mut self.world.move_routes) {
            let actor = match request.target {
                RouteTarget::Hero => Some(&mut self.hero),
                RouteTarget::Event(id) => events
                    .iter()
                    .position(|event| event.id == id)
                    .and_then(|index| self.actors.get_mut(index)),
            };
            if let Some(actor) = actor {
                actor.force_route(request.route);
            }
        }
    }

    /// Moves the hero along its forced route, blocked by the map and the
    /// solid events.
    fn tick_hero(&mut self, player: &mut Player, events: &[WolfMapEvent], map: &MapCollision<'_>) {
        if !self.hero.has_forced_route() {
            return;
        }
        let occupied = self.solid_event_tiles(events);
        let world = WithOccupants {
            world: map,
            occupied: &occupied,
        };
        let context = RouteContext {
            map,
            world: &world,
            leader: (player.tile_x, player.tile_y),
        };
        std::mem::swap(&mut self.hero.body, player);
        self.hero.tick_hero(&context);
        std::mem::swap(&mut self.hero.body, player);
    }

    /// The characters running a forced route.
    fn routes_running(&self, events: &[WolfMapEvent]) -> Vec<RouteTarget> {
        let hero = self.hero.has_forced_route().then_some(RouteTarget::Hero);
        let events = self
            .actors
            .iter()
            .zip(events)
            .filter(|(actor, _)| actor.has_forced_route())
            .map(|(_, event)| RouteTarget::Event(event.id));
        hero.into_iter().chain(events).collect()
    }

    /// Tiles of the events the player cannot walk through: those whose
    /// active page shows a graphic (a character sheet or a tile chip) and is
    /// not "Pass-Through", where they stand and where they are stepping to.
    /// Events with no graphic are walked over.
    pub fn solid_event_tiles(&self, events: &[WolfMapEvent]) -> Vec<(i32, i32)> {
        self.solid_tiles(events, None)
    }

    /// [`Self::solid_event_tiles`] without event `except`.
    fn solid_tiles(&self, events: &[WolfMapEvent], except: Option<usize>) -> Vec<(i32, i32)> {
        let mut tiles = Vec::new();
        for (index, event) in events.iter().enumerate() {
            let Some(page) = self.active_page(event).filter(|_| Some(index) != except) else {
                continue;
            };
            match self.actors.get(index) {
                Some(actor) if actor.is_solid(page) => tiles.extend(actor.occupied_tiles()),
                Some(_) => {}
                None if page.has_graphic() && !page.has_option(page_options::PASS_THROUGH) => {
                    tiles.push((event.x, event.y));
                }
                None => {}
            }
        }
        tiles
    }

    /// Starts the first autorun common event (by ID) whose condition holds as
    /// the main event, and runs it until it first needs the host. `None` if
    /// none starts; else the signal it gave. While its condition holds it
    /// starts again each time it ends, and the player stays put.
    fn start_autorun(&mut self) -> Option<Option<InterpreterSignal>> {
        let event = self.autorun_common_event()?.clone();
        self.interpreter
            .start_common(trigger_scope(self.map_id), &event);
        Some(self.interpreter.resume(ControlInput::NONE, &mut self.world))
    }

    /// The first autorun common event (by ID) whose condition holds.
    fn autorun_common_event(&self) -> Option<&Rc<CommonEventDef>> {
        let scope = trigger_scope(self.map_id);
        let world = &self.world;
        world.common_events.triggered().find(|event| {
            event.trigger == Trigger::Autorun
                && event.may_start(&world.variables, &world.common_selves, scope)
        })
    }

    /// True while the main event runs or has one to start next: a marked
    /// event, an autorun page or an autorun common event.
    fn main_event_pending(&self, events: &[WolfMapEvent]) -> bool {
        self.interpreter.is_running()
            || self.find_marked_event(events).is_some()
            || self.autorun_common_event().is_some()
    }

    /// Runs `event`'s active page until it first needs the host.
    fn start(&mut self, event: &WolfMapEvent) -> Option<InterpreterSignal> {
        let commands = self
            .active_page(event)
            .map_or(&[][..], |page| &page.commands);
        let scope = EventScope {
            map_id: self.map_id,
            event_id: event.id,
        };
        self.interpreter.start(scope, commands);
        self.interpreter
            .resume(ControlInput::default(), &mut self.world)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{ROUTE_SKIP, ROUTE_WAIT};
    use crate::collision::MapCollision;
    use crate::common_event::CommonEvents;
    use crate::direction::Direction;
    use crate::parallel::NO_MAP_EVENT;
    use crate::player::DEFAULT_WALK_TICKS;
    use crate::test_support::{
        at, command, map, message, move_route, test_event, tileset, triggered_common_event,
    };
    use pretty_assertions::assert_eq;
    use wolf_parsers::tileset::passability::ALL_BLOCKED;
    use wolf_parsers::{WolfMap, WolfString, WolfTileSet};

    /// A 9 x 9 open floor (tile 0) with a wall (tile 1) at (6, 2).
    fn floor() -> (WolfMap, WolfTileSet) {
        let mut tiles = vec![0; 81];
        tiles[2 * 9 + 6] = 1;
        (map(9, 9, &[&tiles]), tileset(&[(1, ALL_BLOCKED)]))
    }

    fn held(direction: Option<Direction>, action: bool) -> InputSnapshot {
        InputSnapshot {
            up: direction == Some(Direction::Up),
            down: direction == Some(Direction::Down),
            left: direction == Some(Direction::Left),
            right: direction == Some(Direction::Right),
            action,
            ..InputSnapshot::default()
        }
    }

    fn shown(text: &str) -> Option<InterpreterSignal> {
        Some(InterpreterSignal::ShowMessage(text.to_owned()))
    }

    #[test]
    fn contact_area_extends_by_half_the_range() {
        let inside =
            |event: &WolfMapEvent, x, y| contact_area_contains(event, &event.pages[0], x, y);
        let mut event = test_event(0, 5, 22, TRIGGER_PLAYER_TOUCH, vec![]);
        assert!(inside(&event, 5, 22));
        assert!(!inside(&event, 6, 22) && !inside(&event, 5, 21));
        // "Field Guy": 4 x 4 covers x 3..=7, y 20..=24.
        (event.pages[0].contact_width, event.pages[0].contact_height) = (4, 4);
        assert!(inside(&event, 3, 20) && inside(&event, 7, 24) && inside(&event, 5, 22));
        for (x, y) in [(2, 22), (8, 22), (5, 19), (5, 25)] {
            assert!(!inside(&event, x, y), "({x}, {y})");
        }
        // Odd widths round down: 3 covers x - 1 ..= x + 1.
        (event.pages[0].contact_width, event.pages[0].contact_height) = (3, 0);
        assert!(inside(&event, 4, 22) && inside(&event, 6, 22));
        assert!(!inside(&event, 3, 22) && !inside(&event, 5, 23));
        // No overflow far from the event.
        assert!(!inside(&event, i32::MIN, i32::MAX));
    }

    #[test]
    fn action_key_prefers_the_faced_tile() {
        let mut player = Player::new(4, 4);
        player.facing = Direction::Right;
        let events = [
            test_event(0, 4, 4, TRIGGER_ACTION_KEY, vec![message("under")]),
            test_event(1, 5, 4, TRIGGER_ACTION_KEY, vec![message("front")]),
            test_event(2, 4, 3, TRIGGER_ACTION_KEY, vec![message("above")]),
        ];
        assert_eq!(
            EventRunner::new().find_action_event(&events, &player),
            Some(1)
        );
        player.facing = Direction::Left;
        assert_eq!(
            EventRunner::new().find_action_event(&events, &player),
            Some(0),
            "own tile"
        );
        // Touch events are not started by the action key.
        let touch = [test_event(0, 3, 4, TRIGGER_PLAYER_TOUCH, vec![])];
        assert_eq!(EventRunner::new().find_action_event(&touch, &player), None);
    }

    /// Presses confirm: the hero's input half (after the main event) marks
    /// the action-key events, and the first one marked starts on the next
    /// tick, whose signal this returns.
    fn talk(
        runner: &mut EventRunner,
        player: &mut Player,
        events: &[WolfMapEvent],
        world: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let press = held(None, true);
        assert_eq!(runner.tick(player, &press, events, world), None, "marks");
        runner.tick(player, &press, events, world)
    }

    #[test]
    fn action_key_starts_the_faced_event_and_locks_movement() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("Hi"), message("Bye")],
        )];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4); // faces down, at the event

        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
        assert_eq!(runner.interpreter.event_id(), Some(3));
        assert!(runner.is_busy());
        // Held confirm does not dismiss; directions do not move the player.
        for _ in 0..20 {
            let input = held(Some(Direction::Left), true);
            assert_eq!(runner.tick(&mut player, &input, &events, &world), None);
        }
        assert_eq!(
            (player.tile_x, player.tile_y, player.is_moving),
            (4, 4, false)
        );
        assert_eq!(runner.message(), Some("Hi"));
        // Release, press: next message; again: done.
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(
            runner.tick(&mut player, &held(None, true), &events, &world),
            shown("Bye")
        );
        runner.tick(&mut player, &held(None, false), &events, &world);
        let done = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(done, Some(InterpreterSignal::Completed));
        assert!(!runner.is_busy());
        // The press that dismissed the last message does not restart it.
        assert_eq!(
            runner.tick(&mut player, &held(None, true), &events, &world),
            None
        );
    }

    #[test]
    fn action_key_needs_an_event_and_a_resting_player() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(0, 4, 6, TRIGGER_ACTION_KEY, vec![message("Hi")])];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        // Nothing in front: the press is spent.
        assert_eq!(
            runner.tick(&mut player, &held(None, true), &events, &world),
            None
        );
        // Walking down toward the event: a press mid-step does nothing.
        runner.tick(
            &mut player,
            &held(Some(Direction::Down), false),
            &events,
            &world,
        );
        assert!(player.is_moving);
        let mid_step = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(mid_step, None);
        for _ in 0..DEFAULT_WALK_TICKS {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        assert_eq!((player.tile_y, player.is_moving), (5, false));
        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
    }

    #[test]
    fn marked_events_start_in_map_order_one_after_another() {
        // Game.exe marks every action-key event on the hero's tile and the
        // first on the faced tile, then starts
        // the first marked by map index; the others keep their marks and
        // start in turn.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            test_event(0, 4, 5, TRIGGER_ACTION_KEY, vec![message("front")]),
            test_event(1, 4, 4, TRIGGER_ACTION_KEY, vec![message("under")]),
            test_event(2, 4, 5, TRIGGER_ACTION_KEY, vec![message("behind")]),
        ];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4); // faces down
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("front")
        );
        runner.tick(&mut player, &held(None, false), &events, &world);
        let done = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(done, Some(InterpreterSignal::Completed));
        // Event 1 (own tile) was marked too and starts by itself; event 2
        // (faced, but after event 0) was not.
        assert_eq!(
            runner.tick(&mut player, &held(None, false), &events, &world),
            shown("under")
        );
        runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(
            runner.tick(&mut player, &held(None, false), &events, &world),
            None
        );
        assert!(!runner.is_busy());
    }

    #[test]
    fn touch_fires_on_arrival_and_holds_the_player() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(
            0,
            4,
            2,
            TRIGGER_PLAYER_TOUCH,
            vec![message("Ouch")],
        )];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let up = held(Some(Direction::Up), false);
        // Step onto (4, 3): nothing. Arriving on (4, 2) fires the event, and
        // the step chained toward (4, 1) is cancelled.
        let mut signals = Vec::new();
        for _ in 0..=2 * DEFAULT_WALK_TICKS {
            signals.extend(runner.tick(&mut player, &up, &events, &world));
        }
        assert_eq!(
            signals,
            vec![InterpreterSignal::ShowMessage("Ouch".to_owned())]
        );
        assert_eq!(
            (player.tile_x, player.tile_y, player.is_moving),
            (4, 2, false)
        );
        assert!(runner.is_busy());
    }

    #[test]
    fn touch_fires_when_blocked_by_the_area() {
        // The event's area covers the wall at (6, 2): bumping into it fires.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut event = test_event(0, 6, 2, TRIGGER_PLAYER_TOUCH, vec![message("My field!")]);
        event.pages[0].contact_width = 0;
        let events = [event];
        let mut runner = EventRunner::new();
        let mut player = Player::new(5, 2);
        let right = held(Some(Direction::Right), false);
        // The bump marks it; it starts on the next tick.
        assert_eq!(runner.tick(&mut player, &right, &events, &world), None);
        assert_eq!(
            runner.tick(&mut player, &right, &events, &world),
            shown("My field!")
        );
        assert_eq!((player.tile_x, player.facing), (5, Direction::Right));
    }

    /// `event` shown as a character sheet.
    fn visible(mut event: WolfMapEvent) -> WolfMapEvent {
        event.pages[0].graphic_name = WolfString::new("CharaChip/Npc.png");
        event
    }

    /// Holds `input` for `ticks` ticks; returns the player's final tile.
    fn hold_for(
        runner: &mut EventRunner,
        player: &mut Player,
        input: InputSnapshot,
        events: &[WolfMapEvent],
        world: &MapCollision<'_>,
        ticks: u8,
    ) -> (i32, i32) {
        for _ in 0..ticks {
            runner.tick(player, &input, events, world);
        }
        (player.tile_x, player.tile_y)
    }

    #[test]
    fn visible_events_are_solid() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let up = held(Some(Direction::Up), false);
        // An NPC (character sheet) and a chest (tile chip) both stop the
        // player one tile short.
        let mut chest = test_event(0, 4, 2, 0, vec![message("Hi")]);
        chest.pages[0].graphic_tile_id = 863;
        for events in [
            [visible(test_event(0, 4, 2, 0, vec![message("Hi")]))],
            [chest],
        ] {
            let mut runner = EventRunner::new();
            let mut player = Player::new(4, 4);
            let end = hold_for(&mut runner, &mut player, up, &events, &world, 40);
            assert_eq!(end, (4, 3));
            assert_eq!(player.facing, Direction::Up);
        }
    }

    #[test]
    fn pass_through_invisible_and_hidden_events_are_not_solid() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let up = held(Some(Direction::Up), false);
        let mut pass_through = visible(test_event(0, 4, 3, 0, Vec::new()));
        pass_through.pages[0].flags |= page_options::PASS_THROUGH;
        let invisible = test_event(0, 4, 3, 0, Vec::new());
        let mut hidden = visible(test_event(0, 4, 3, 0, Vec::new()));
        require(&mut hidden, 0, 2_000_000, 1);
        for event in [pass_through, invisible, hidden] {
            let mut runner = EventRunner::new();
            let mut player = Player::new(4, 4);
            let events = [event];
            let end = hold_for(&mut runner, &mut player, up, &events, &world, 9);
            assert_eq!(end, (4, 3));
        }
    }

    #[test]
    fn diagonals_slide_past_a_solid_event() {
        // An NPC right of the player: up-right would cut its corner, so the
        // player slides up, still facing the diagonal.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(0, 5, 4, 0, Vec::new()))];
        let up_right = InputSnapshot {
            up: true,
            right: true,
            ..InputSnapshot::default()
        };
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &up_right, &events, &world);
        assert_eq!((player.target_x, player.target_y), (4, 3));
        assert_eq!(player.facing, Direction::UpRight);
    }

    #[test]
    fn touch_npcs_fire_when_bumped() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            4,
            3,
            TRIGGER_PLAYER_TOUCH,
            vec![message("Hey!")],
        ))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let up = held(Some(Direction::Up), false);
        assert_eq!(runner.tick(&mut player, &up, &events, &world), None);
        assert_eq!(
            runner.tick(&mut player, &up, &events, &world),
            shown("Hey!")
        );
        assert_eq!((player.tile_x, player.tile_y), (4, 4));
    }

    /// `event` walking `route` (move type "Custom", every frame).
    fn routed(mut event: WolfMapEvent, route: &[u8], flags: u8) -> WolfMapEvent {
        let page = &mut event.pages[0];
        page.move_type = crate::actor::MOVE_TYPE_CUSTOM;
        page.movement_settings = [3, 3, 0];
        page.route_flags = flags;
        page.route = route
            .iter()
            .map(|&id| wolf_parsers::RouteCommand {
                id,
                args: Vec::new(),
            })
            .collect();
        visible(event)
    }

    #[test]
    fn npcs_walk_their_routes_and_take_their_triggers_along() {
        // An NPC at (2, 2) steps right once (route command 2).
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [routed(
            test_event(0, 2, 2, 0, vec![message("Moved!")]),
            &[2],
            0,
        )];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(3, 4);
        let idle = held(None, false);
        let end = hold_for(&mut runner, &mut player, idle, &events, &world, 9);
        assert_eq!(end, (3, 4), "the player stayed");
        assert_eq!(runner.event_position(0, &events[0]), (3, 2));
        // Its tile is solid where it now stands, not where it started.
        assert_eq!(runner.solid_event_tiles(&events), [(3, 2)]);
        // Facing it from below starts it.
        player.warp(3, 3);
        player.facing = Direction::Up;
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("Moved!")
        );
    }

    #[test]
    fn npcs_do_not_walk_into_the_player() {
        // The route steps down into the player's tile and does not skip.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [routed(test_event(0, 2, 2, 0, Vec::new()), &[0], 0)];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(2, 3);
        let idle = held(None, false);
        hold_for(&mut runner, &mut player, idle, &events, &world, 30);
        assert_eq!(runner.event_position(0, &events[0]), (2, 2));
        // Once the player leaves, it goes.
        player.warp(5, 5);
        hold_for(&mut runner, &mut player, idle, &events, &world, 9);
        assert_eq!(runner.event_position(0, &events[0]), (2, 3));
    }

    #[test]
    fn move_routes_walk_the_hero_and_events_and_can_be_waited_for() {
        // Event 3 below the player: the hero steps left and the event waits
        // for it, then the event steps right on a route of its own.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let commands = vec![
            move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(1, &[])]),
            move_route(-1, ROUTE_SKIP, &[(2, &[])]),
            message("done"),
        ];
        let events = [test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands)];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        // Tick 2 starts the event, whose 201 hands the hero its route; the
        // hero follows it in its movement half, from tick 3 on.
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        assert!(!player.is_moving);
        assert_eq!(runner.world.routes_running, [RouteTarget::Hero]);
        // Held right meanwhile does not move the hero.
        let right = held(Some(Direction::Right), false);
        let mut shown_at = None;
        for tick in 3..=20 {
            if runner.tick(&mut player, &right, &events, &world) == shown("done") {
                shown_at = Some(tick);
                break;
            }
        }
        // The step ends on tick 11 before the main event, which runs the
        // event's 201 that tick and its message on tick 12.
        assert_eq!(shown_at, Some(12));
        assert_eq!((player.tile_x, player.tile_y), (3, 4));
        assert_eq!(runner.world.routes_running, [RouteTarget::Event(3)]);
        // Arrived after its 8-tick step; the route ends once the pause of
        // the page's move frequency (16 ticks) after its command is over.
        for _ in 0..8 {
            runner.tick(&mut player, &right, &events, &world);
        }
        assert_eq!(runner.event_position(0, &events[0]), (5, 5));
        for _ in 0..16 {
            runner.tick(&mut player, &right, &events, &world);
        }
        assert_eq!(runner.world.routes_running, []);
    }

    #[test]
    fn touch_events_that_finish_at_once_do_not_stop_walking() {
        // A Sample Game encounter: a touch area whose only command (a common
        // event call) is skipped.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut event = test_event(0, 4, 4, TRIGGER_PLAYER_TOUCH, vec![]);
        event.pages[0].commands = vec![command(210, &[500037])];
        (event.pages[0].contact_width, event.pages[0].contact_height) = (8, 8);
        let events = [event];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let right = held(Some(Direction::Right), false);
        let mut signals = Vec::new();
        for _ in 0..=DEFAULT_WALK_TICKS {
            signals.extend(runner.tick(&mut player, &right, &events, &world));
        }
        // Arrived on (5, 4) and chained the next step without a pause.
        assert_eq!(signals, vec![InterpreterSignal::Completed]);
        assert_eq!(
            (player.tile_x, player.target_x, player.is_moving),
            (5, 6, true)
        );
    }

    #[test]
    fn transfers_pause_the_event_for_the_host() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let transfer = command(130, &[-1, 12, 24, 2, 16]);
        let events = [test_event(6, 4, 3, TRIGGER_PLAYER_TOUCH, vec![transfer])];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let mut signals = Vec::new();
        for _ in 0..=DEFAULT_WALK_TICKS {
            signals.extend(runner.tick(
                &mut player,
                &held(Some(Direction::Up), false),
                &events,
                &world,
            ));
        }
        let expected = InterpreterSignal::MapTransfer {
            target: -1,
            map_id: 2,
            x: 12,
            y: 24,
            flags: 16,
        };
        assert_eq!(signals, vec![expected]);
        assert_eq!((player.tile_y, player.is_moving), (3, false));
        // The host warps the player; the event then finishes.
        player.warp(12, 24);
        let next = runner.tick(&mut player, &InputSnapshot::default(), &events, &world);
        assert_eq!(next, Some(InterpreterSignal::Completed));
        assert_eq!((player.tile_x, player.tile_y), (12, 24));
    }

    /// Page `page` of `event` shows while `variable == value`.
    fn require(event: &mut WolfMapEvent, page: usize, variable: i32, value: i32) {
        let page = &mut event.pages[page];
        page.condition_operators[0] = 0x21;
        page.condition_variables[0] = variable;
        page.condition_values[0] = value;
    }

    #[test]
    fn the_highest_page_whose_conditions_hold_is_active() {
        // Sample Game "Chest": page 1 (opened) while self variable 0 is 1.
        let mut chest = test_event(12, 7, 15, TRIGGER_ACTION_KEY, vec![]);
        chest.pages.push(chest.pages[0].clone());
        require(&mut chest, 1, 1_100_000, 1);
        let mut vars = VariableStore::new();
        assert_eq!(active_page_index(&chest, &vars, 1), Some(0));
        let scope = EventScope {
            map_id: 1,
            event_id: 12,
        };
        vars.set_int(scope, 1_100_000, 1);
        assert_eq!(active_page_index(&chest, &vars, 1), Some(1));
        // Self variables are per map: the same event ID elsewhere is closed.
        assert_eq!(active_page_index(&chest, &vars, 2), Some(0));
        // The town chest stores the condition as 1000000.
        require(&mut chest, 1, 1_000_000, 1);
        assert_eq!(active_page_index(&chest, &vars, 1), Some(1));
    }

    #[test]
    fn events_without_a_valid_page_are_hidden() {
        // Sample Game "Yuichi": shown while self variable 0 is 0.
        let mut yuichi = test_event(0, 9, 15, TRIGGER_ACTION_KEY, vec![message("Hi")]);
        require(&mut yuichi, 0, 1_100_000, 0);
        let mut runner = EventRunner::new();
        runner.map_id = 1;
        let player = Player::new(9, 14);
        let events = [yuichi];
        assert!(runner.active_page(&events[0]).is_some());
        assert_eq!(runner.find_action_event(&events, &player), Some(0));
        let scope = EventScope {
            map_id: 1,
            event_id: 0,
        };
        runner.world.variables.set_int(scope, 1_100_000, 1);
        assert!(runner.active_page(&events[0]).is_none());
        assert_eq!(runner.find_action_event(&events, &player), None);
        // Unknown comparisons and other operators.
        let mut odd = test_event(1, 0, 0, TRIGGER_ACTION_KEY, vec![]);
        odd.pages[0].condition_operators[0] = 0x91;
        assert_eq!(active_page_index(&odd, &VariableStore::new(), 1), None);
        odd.pages[0].condition_operators[0] = 0x01; // '>' 0
        odd.pages[0].condition_variables[0] = 2_000_000;
        let mut vars = VariableStore::new();
        assert_eq!(active_page_index(&odd, &vars, 1), None);
        vars.set_int(scope, 2_000_000, 1);
        assert_eq!(active_page_index(&odd, &vars, 1), Some(0));
    }

    #[test]
    fn opening_a_chest_switches_its_page() {
        // Sample Game town "Chest": page 0 sets self variable 0 and shows a
        // message; page 1 (open) has no commands.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let open_it = vec![
            command(121, &[1_100_000, 1, 0, 0]),
            message("The chest contained the Dungeon Key!"),
        ];
        let mut chest = test_event(12, 4, 5, TRIGGER_ACTION_KEY, open_it);
        chest.pages.push(
            test_event(12, 4, 5, TRIGGER_ACTION_KEY, vec![])
                .pages
                .remove(0),
        );
        chest.pages[1].graphic_tile_id = 871;
        require(&mut chest, 1, 1_000_000, 1);
        let events = [chest];
        let mut runner = EventRunner::new();
        runner.map_id = 1;
        let mut player = Player::new(4, 4);
        assert_eq!(
            runner.active_page(&events[0]).map(|p| p.graphic_tile_id),
            Some(-1)
        );
        let opened = talk(&mut runner, &mut player, &events, &world);
        assert_eq!(opened, shown("The chest contained the Dungeon Key!"));
        // The page switches as soon as the variable is set.
        assert_eq!(
            runner.active_page(&events[0]).map(|p| p.graphic_tile_id),
            Some(871)
        );
        runner.tick(&mut player, &held(None, false), &events, &world);
        let done = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(done, Some(InterpreterSignal::Completed));
        // Talking to it again runs page 1: nothing to show.
        runner.tick(&mut player, &held(None, false), &events, &world);
        let again = talk(&mut runner, &mut player, &events, &world);
        assert_eq!(again, Some(InterpreterSignal::Completed));
    }

    #[test]
    fn choices_take_cursor_and_cancel_presses() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut prompt = command(102, &[0x32]);
        prompt.str_args = ["Yes", "No"].map(wolf_parsers::WolfString::new).to_vec();
        let mut yes = message("Yes!");
        yes.branch_depth = 1;
        let mut no = message("No!");
        no.branch_depth = 1;
        let script = vec![
            prompt,
            command(401, &[2]),
            yes,
            command(401, &[3]),
            no,
            command(499, &[]),
        ];
        let events = [test_event(0, 4, 5, TRIGGER_ACTION_KEY, script)];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let started = talk(&mut runner, &mut player, &events, &world);
        assert!(matches!(
            started,
            Some(InterpreterSignal::ShowChoices { .. })
        ));
        // Holding down moves the cursor once, not every tick.
        for _ in 0..5 {
            runner.tick(
                &mut player,
                &held(Some(Direction::Down), false),
                &events,
                &world,
            );
        }
        assert_eq!(runner.interpreter.choices().map(|p| p.cursor), Some(1));
        assert_eq!(
            (player.tile_x, player.tile_y),
            (4, 4),
            "movement stays locked"
        );
        let picked = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(picked, shown("No!"));
    }

    // ---- autorun and parallel map events -----------------------------------

    #[test]
    fn autorun_map_events_start_by_themselves_and_restart_while_shown() {
        // Event 4 (autorun) counts its passes in V[0]; on the third pass it
        // sets its self variable 0, which hides the page. Event 2 is also
        // autorun but its page needs V[9] == 1: the first shown by map order
        // wins, and map events go before autorun common events.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut counter = test_event(
            4,
            1,
            1,
            TRIGGER_AUTORUN,
            vec![
                command(121, &[2_000_000, 1, 0, 0x100]),
                command(111, &[1, 2_000_000, 3, 2]),
                command(401, &[1]),
                at(1, command(121, &[1_100_000, 1, 0, 0])),
                command(499, &[]),
            ],
        );
        require(&mut counter, 0, 1_100_000, 0);
        let mut later = test_event(2, 2, 1, TRIGGER_AUTORUN, vec![message("second")]);
        require(&mut later, 0, 2_000_009, 1);
        let events = [later, counter];
        let common = triggered_common_event(
            5,
            0x21,
            2_000_001,
            0,
            vec![command(121, &[2_000_002, 1, 0, 0x100])],
        );
        let mut runner = runner_with(&[common]);
        let mut player = Player::new(4, 4);
        let left = held(Some(Direction::Left), false);
        let signal = runner.tick(&mut player, &left, &events, &world);
        assert_eq!(signal, Some(InterpreterSignal::Completed));
        assert_eq!(v(&runner, 0), 1, "started on the first tick");
        assert_eq!(v(&runner, 2), 0, "the common event waits its turn");
        assert_eq!((player.tile_x, player.is_moving), (4, false), "held");
        runner.tick(&mut player, &left, &events, &world);
        runner.tick(&mut player, &left, &events, &world);
        assert_eq!(v(&runner, 0), 3, "restarted after each pass");
        // Hidden now: the common autorun event runs, then the player walks.
        runner.tick(&mut player, &left, &events, &world);
        assert_eq!((v(&runner, 0), v(&runner, 2)), (3, 1));
        // The other autorun event shows its page once V[9] == 1.
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_009, 1);
        assert_eq!(runner.find_autorun_event(&events), Some(0));
        assert_eq!(
            runner.tick(&mut player, &left, &events, &world),
            shown("second")
        );
        assert_eq!(runner.interpreter.event_id(), Some(2));
    }

    #[test]
    fn parallel_map_events_run_beside_the_main_event_until_their_page_changes() {
        // Event 7 adds 1 to V[0] and waits a tick: one pass every 2 ticks,
        // also while a message is shown. Page 1 (self variable 0 == 1) adds
        // 10 instead and starts from its first command.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut pulse = test_event(
            7,
            1,
            1,
            TRIGGER_PARALLEL,
            vec![command(121, &[2_000_000, 1, 0, 0x100]), command(180, &[1])],
        );
        pulse.pages.push(pulse.pages[0].clone());
        pulse.pages[1].commands =
            vec![command(121, &[2_000_000, 10, 0, 0x100]), command(180, &[5])];
        require(&mut pulse, 1, 1_100_000, 1);
        let greeter = test_event(3, 4, 5, TRIGGER_ACTION_KEY, vec![message("Hi")]);
        let events = [pulse, greeter];
        let mut runner = runner_with(&[]);
        let mut player = Player::new(4, 4);
        let none = held(None, false);
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!(v(&runner, 0), 1);
        assert!(runner.parallel_events.is_running(7), "waiting its tick");
        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
        hold_for(&mut runner, &mut player, none, &events, &world, 3);
        assert_eq!(v(&runner, 0), 3, "beside the message");
        assert!(runner.is_busy());

        // Mid-wait the page switches: the run starts over on page 1.
        let scope = EventScope {
            map_id: 1,
            event_id: 7,
        };
        runner.world.variables.set_int(scope, 1_100_000, 1);
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!(v(&runner, 0), 13);
        hold_for(&mut runner, &mut player, none, &events, &world, 5);
        assert_eq!(v(&runner, 0), 13, "in its 5-tick wait");
        // Hidden: the run stops.
        runner.world.variables.set_int(scope, 1_100_000, 2);
        let mut hidden = events.clone();
        require(&mut hidden[0], 0, 1_100_000, 0);
        require(&mut hidden[0], 1, 1_100_000, 1);
        hold_for(&mut runner, &mut player, none, &hidden, &world, 10);
        assert_eq!(v(&runner, 0), 13);
        assert!(!runner.parallel_events.is_running(7));
    }

    // ---- autorun and parallel common events --------------------------------

    fn runner_with(events: &[wolf_parsers::CommonEvent]) -> EventRunner {
        let mut runner = EventRunner::new();
        runner.map_id = 1;
        runner.world.common_events = CommonEvents::new(events);
        runner
    }

    fn v(runner: &EventRunner, n: i32) -> i32 {
        runner
            .world
            .variables
            .get_int(trigger_scope(1), 2_000_000 + n)
    }

    #[test]
    fn autorun_common_events_hold_the_player_while_their_condition_holds() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        // Autorun while V[1] == 1 (0x21); counts its passes in V[0].
        let autorun = triggered_common_event(
            5,
            0x21,
            2_000_001,
            1,
            vec![command(121, &[2_000_000, 1, 0, 0x100]), command(180, &[1])],
        );
        let mut runner = runner_with(&[autorun]);
        let mut player = Player::new(4, 4);
        let left = held(Some(Direction::Left), false);
        hold_for(
            &mut runner,
            &mut player,
            left,
            &[],
            &world,
            DEFAULT_WALK_TICKS,
        );
        hold_for(&mut runner, &mut player, held(None, false), &[], &world, 20);
        let x = player.tile_x;
        assert!(x < 4 && !runner.is_busy(), "off: walks");
        assert_eq!(v(&runner, 0), 0);

        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_001, 1);
        hold_for(&mut runner, &mut player, left, &[], &world, 10);
        assert_eq!(v(&runner, 0), 5, "restarts after each pass");
        assert_eq!((player.tile_x, player.is_moving), (x, false), "held");
        runner.tick(&mut player, &left, &[], &world);
        assert!(runner.is_busy());
        assert_eq!(runner.interpreter.root_common_event(), Some(5));
        assert_eq!(
            runner.interpreter.scope().map(|scope| scope.event_id),
            Some(NO_MAP_EVENT)
        );

        // Off: the pass running ends, and the player walks again.
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_001, 0);
        hold_for(&mut runner, &mut player, left, &[], &world, 2);
        assert!(!runner.is_busy() && player.is_moving);
        assert_eq!(v(&runner, 0), 6);
    }

    #[test]
    fn parallel_common_events_run_beside_the_main_event() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        // Copies "Event Active?" into V[5] and counts ticks in V[6].
        let watch = triggered_common_event(
            1,
            0x23,
            2_000_000,
            0,
            vec![
                command(121, &[2_000_005, SYSTEM_EVENT_ACTIVE, 0, 0]),
                command(121, &[2_000_006, 1, 0, 0x100]),
            ],
        );
        let mut runner = runner_with(&[watch]);
        let events = [test_event(3, 4, 5, TRIGGER_ACTION_KEY, vec![message("Hi")])];
        let mut player = Player::new(4, 4);
        let (none, confirm) = (held(None, false), held(None, true));

        runner.tick(&mut player, &none, &events, &world);
        assert_eq!((v(&runner, 5), v(&runner, 6)), (0, 1));
        // The press marks the event; it starts on the next tick. System
        // variable 13 is set at the start of the tick, so the parallel
        // event sees the main event from the tick after that on.
        assert_eq!(runner.tick(&mut player, &confirm, &events, &world), None);
        assert_eq!(
            runner.tick(&mut player, &none, &events, &world),
            shown("Hi")
        );
        assert_eq!((v(&runner, 5), v(&runner, 6)), (0, 3));
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!((v(&runner, 5), v(&runner, 6)), (1, 4), "beside the message");
        assert_eq!(
            runner.tick(&mut player, &confirm, &events, &world),
            Some(InterpreterSignal::Completed)
        );
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!((v(&runner, 5), v(&runner, 6)), (0, 6));
    }

    #[test]
    fn parallel_transfers_reach_the_host() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mover = triggered_common_event(
            1,
            0x23,
            2_000_000,
            0,
            vec![command(130, &[-1, 7, 2, 3, 0]), command(180, &[100])],
        );
        let mut runner = runner_with(&[mover]);
        let mut player = Player::new(4, 4);
        assert_eq!(
            runner.tick(&mut player, &held(None, false), &[], &world),
            Some(InterpreterSignal::MapTransfer {
                target: -1,
                map_id: 3,
                x: 7,
                y: 2,
                flags: 0,
            })
        );
        assert_eq!(
            runner.tick(&mut player, &held(None, false), &[], &world),
            None
        );
    }
}
