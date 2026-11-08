//! Map event pages, start conditions (action key, player touch, autorun,
//! parallel process) and the per-tick driver that runs triggered events,
//! autorun and parallel common events, and locks player movement meanwhile.

use std::rc::Rc;
use std::sync::Arc;

use wolf_parsers::map::{WolfEventPage, WolfMapEvent, page_options};

use crate::actor::{
    CharacterSettings, EventActor, MoveRoute, RouteContext, RouteHost, RouteTarget, StepAttempt,
};
use crate::audio::{SE_LIST_TYPE, SoundEffect, list_entry};
use crate::character_effect::CharacterChange;
use crate::character_path::{LARGE_BUDGET, Mover as PathMover, Plan, REPLAN};
use crate::collision::{
    CollisionWorld, MapCollision, NoClip, Occupant, UnitOccupants, WithOccupants,
};
use crate::common_event::{CommonEventDef, Trigger};
use crate::contact::{self, EventBody, HalfPoint, StepUnit};
use crate::database::{Databases, DbAddress, DbCell, DbKind, map_loop};
use crate::direction::Direction;
use crate::find_path::{self, Entity};
use crate::follower::FOLLOWER_COUNT;
use crate::input::{
    DirectionRepeat, DirectionState, HeldFrames, InputSnapshot, RepeatSettings, WaitCodes,
};
use crate::interpreter::{
    ControlInput, EventInterpreter, EventWorld, InterpreterSignal, UnsupportedCommand,
};
use crate::key_input::BasicKeyReads;
use crate::map_info::{CharacterInfo, EventInfo, MapGrid};
use crate::message::ShownMessage;
use crate::native_characters::{LiveEvent, MapEventPages};
use crate::parallel::{
    NO_MAP_EVENT, ParallelCommonEvents, ParallelMapEvents, ParallelPage, trigger_scope,
};
use crate::player::{DEFAULT_SPEED_TABLE, Player};
use crate::random::SharedRandom;
use crate::save::SavedEvent;
use crate::screen::{CameraSpace, follow_camera};
use crate::system_info::{
    ERASE_HALTS_ROUTE_VERSION, LATEST_ADJUSTED_VERSION, NO_CHOICE_CURSOR, SYSTEM_CHOICE_CURSOR,
    SYSTEM_MESSAGE_SHOWING, SYSTEM_MOUSE_X, SYSTEM_MOUSE_Y, SYSTEM_SCREEN_HEIGHT,
    SYSTEM_SCREEN_WIDTH,
};
use crate::variables::{
    CommonSelves, Comparison, EventScope, HeroFields, HeroWrite, VarRef, VariableStore,
};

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
/// `trigger_type` of events started by touching the player ("Event
/// Touch"): the hero standing in their area, bumping into them, or the
/// event walking into the hero.
pub const TRIGGER_EVENT_TOUCH: u8 = 4;

/// Map ID used for self variables while the current map's ID is unknown.
pub const UNKNOWN_MAP_ID: u32 = u32::MAX;

/// Commands the main event runs in one tick, its chained events included,
/// before the runner leaves the rest to the next tick: Game.exe's
/// per-frame guard (reset by the map update).
pub const FRAME_COMMAND_LIMIT: u64 = 5_000_000;

/// System variable 13, "Event Active? (1: Yes)" (`Editor.Lang.SystemValue`):
/// 1 while the main event runs. Sample Game CE 126 ignores the menu key
/// while it is set.
pub const SYSTEM_EVENT_ACTIVE: i32 = 9_000_013;

/// System variable 35, "Hero Moving? (1=YES)": 1 while the hero is between
/// tiles. Sample Game-era footsteps (the v2 game CE 25)
/// test it.
const SYSTEM_HERO_MOVING: u32 = 35;
/// The farthest half-tile position (per axis) command 130 may put a map
/// event at; a safety bound, far beyond any map, not a Game.exe limit.
const MAX_EVENT_TRANSFER_UNITS: i32 = i16::MAX as i32;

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

/// Whether the main event's `signal` moves the hero to another place (a
/// transfer, a loaded save) or ends the game (command 175): it wins
/// over the background events' signals and ends the chaining of events.
/// The shadow sprite number a page shows: 255 is none.
fn shadow_number(graphic: u8) -> i32 {
    if graphic == u8::MAX {
        -1
    } else {
        i32::from(graphic)
    }
}

/// A drawn position in pixels as Game.exe keeps it, in quarter pixels
/// (rounded to the nearest).
fn quarter_pixels((x, y): (f32, f32)) -> (i32, i32) {
    #[allow(clippy::cast_possible_truncation)]
    let quarter = |pixels: f32| (pixels * 4.0).round() as i32;
    (quarter(x), quarter(y))
}

fn takes_the_host(signal: Option<&InterpreterSignal>) -> bool {
    matches!(
        signal,
        Some(
            InterpreterSignal::MapTransfer { .. }
                | InterpreterSignal::GameLoaded { .. }
                | InterpreterSignal::ExitGame
                | InterpreterSignal::ReturnToTitle
        )
    )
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
///   player is at rest marks the events on its tile and the first in front
///   of it, or past a counter (see [`Self::mark_action_events`]);
/// - player touch: the player arrives on a tile in an event's contact area,
///   or tries to step into one and is blocked (an area can cover tiles the
///   player cannot enter, like "Field Guy"'s field), which marks it;
/// - event touch: the player stands in the event's area, bumps into it, or
///   the event stands or tries to step where the player is.
///
/// The contact areas are Game.exe's, in half tiles ([`crate::contact`]).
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
    /// The followers' route settings and forced routes (command 201 on
    /// `-3..=-7`); the follower is the body while one runs.
    follower_actors: [EventActor; FOLLOWER_COUNT],
    /// The hero's "1x1 Hitbox": Game.dat settings byte 9 is 1 (the Sample
    /// Game's), set by the host from [`crate::SystemInfo`].
    pub hero_full_hitbox: bool,
    /// Game.dat's character settings (diagonal sprites, movement
    /// directions), set by the host.
    pub character_settings: CharacterSettings,
    /// How far characters step: whole tiles (the engine's default), or the
    /// game's own "Default Character Movement Unit" when the host runs it
    /// ([`crate::SystemInfo::step_unit`]). With [`StepUnit::Half`]
    /// the hero and map events move in half tiles through Game.exe's
    /// passability test, and the action key reads the faced position and
    /// the six counter positions as Game.exe does with settings byte 8 = 0.
    pub step_unit: StepUnit,
    /// Commands the main event may run in one tick, chained events
    /// included ([`FRAME_COMMAND_LIMIT`] unless changed).
    pub frame_command_limit: u64,
    /// Pixels per tile ([`crate::SystemInfo::tile_size`], Game.exe's
    /// tile size), for pixel movement (command 290 type 7) and route
    /// command 53's rounding; set by the host, 16 unless changed.
    pub tile_size: i32,
    /// Advance per frame (quarter pixels) by move speed for map events,
    /// from `Game.dat`'s event speed words ([`crate::SystemInfo`]); set by
    /// the host, the standard doubling unless changed.
    pub event_speed_table: [u16; 7],
    /// Whether the current map wraps on its x / y axis (Game.exe's, set from the map's loop setting by
    /// [`Self::refresh_map_loop`] whenever the host loads a map).
    pub map_loop: (bool, bool),
    /// `Game.dat`'s adjusted version ([`crate::SystemInfo::adjusted_version`]),
    /// set by the host; the historical gates read it. Latest unless changed.
    pub adjusted_version: i32,
    /// Start marks (Game.exe's), one per map event in map order:
    /// set by the hero's action-key and touch checks, cleared when the
    /// event starts as the main event.
    marks: Vec<bool>,
    /// The keys the hero and the windows read: the host's input as it is.
    keys: KeyTracker,
    /// The keys the parallel interpreters read: [`Self::keys`] plus
    /// [`Self::walk_key`].
    read_keys: KeyTracker,
    /// A direction the host's tap walk makes the parallel interpreters' key reads (command 123,
    /// basic keys) see as held, set by the host for each tick ([`Self::set_walk_key`]).
    walk_key: Option<Direction>,
    /// Sound effects route commands played (46), oldest first.
    route_sounds: Vec<SoundEffect>,
    /// The current map's tiles for command 124, rebuilt when the
    /// map's tile IDs change.
    grid: Arc<MapGrid>,
    /// The pages of the map's events, kept for a save of the map; rebuilt
    /// with the actors.
    pages: MapEventPages,
    /// Buffers the tick refills ([`TickScratch`]).
    scratch: TickScratch,
}

/// Buffers the tick refills instead of allocating anew: the characters a step is tested against,
/// the tiles they hold, the pages that run in parallel. They carry no state between uses, so a
/// copy starts with empty ones and two runners compare equal whatever they hold.
#[derive(Debug, Default)]
struct TickScratch {
    entities: Vec<Entity>,
    tiles: Vec<(i32, i32)>,
    occupants: Vec<Occupant>,
    /// `(event ID, page)` of the parallel pages shown this tick.
    parallel: Vec<(u32, usize)>,
}

impl Clone for TickScratch {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for TickScratch {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// What the runner remembers of a stream of key input from one tick to the next: the buttons of
/// the tick before, how long each key has been held, the direction keys that count, and the
/// frames the 8-dir code has kept (for the key repeat).
#[derive(Debug, Clone, Copy, PartialEq)]
struct KeyTracker {
    /// Buttons of the previous tick, so a held button is one press.
    previous: InputSnapshot,
    held_frames: HeldFrames,
    directions: DirectionState,
    repeat: DirectionRepeat,
}

impl KeyTracker {
    const NONE: Self = Self {
        previous: InputSnapshot::NONE,
        held_frames: HeldFrames::NONE,
        directions: DirectionState::NONE,
        repeat: DirectionRepeat::NONE,
    };

    /// Takes the tick's `input` in and gives what the interpreters read of it.
    fn advance(&mut self, input: &InputSnapshot, repeat_settings: &RepeatSettings) -> ControlInput {
        let previous_directions = self.directions.codes();
        self.directions = self.directions.next(input, &self.previous);
        let directions = self.directions.codes();
        self.repeat = self.repeat.next(&directions, &previous_directions);
        self.held_frames.update(input, &directions);
        let control = ControlInput {
            held_frames: self.held_frames,
            directions,
            previous_directions,
            wait: WaitCodes::pressed(input, &self.previous, &directions, &previous_directions)
                .repeated(&directions, self.repeat, &self.held_frames, repeat_settings),
            ..ControlInput::between(input, &self.previous)
        };
        self.previous = *input;
        control
    }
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
            follower_actors: std::array::from_fn(|_| EventActor::hero()),
            hero_full_hitbox: false,
            character_settings: CharacterSettings::default(),
            step_unit: StepUnit::Whole,
            frame_command_limit: FRAME_COMMAND_LIMIT,
            tile_size: DEFAULT_TILE_SIZE,
            event_speed_table: DEFAULT_SPEED_TABLE,
            map_loop: (false, false),
            adjusted_version: LATEST_ADJUSTED_VERSION,
            marks: Vec::new(),
            keys: KeyTracker::NONE,
            read_keys: KeyTracker::NONE,
            walk_key: None,
            route_sounds: Vec::new(),
            grid: Arc::default(),
            pages: MapEventPages::default(),
            scratch: TickScratch::default(),
        }
    }
}

impl EventRunner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the loop setting of the current map from the system database
    /// ([`map_loop`]); the host calls it after setting [`Self::map_id`] or
    /// the databases.
    pub fn refresh_map_loop(&mut self) {
        self.map_loop = map_loop(&self.world.databases, self.map_id);
    }

    /// True while an event runs; the player does not move meanwhile.
    pub fn is_busy(&self) -> bool {
        self.interpreter.is_running()
    }

    /// The message shown by the running event, if any.
    pub fn message(&self) -> Option<&str> {
        self.interpreter.message()
    }

    /// [`Self::message`] with its expanded lines, for the message window.
    pub fn shown_message(&self) -> Option<&ShownMessage> {
        self.interpreter.shown_message()
    }

    /// Shows the running event's message at once, up to its next `\!` or its
    /// end ([`ShownMessage::finish_reveal`]), for headless bots that do not
    /// wait for the typewriter.
    pub fn finish_message_reveal(&mut self) {
        self.interpreter.finish_message_reveal();
    }

    /// The sound effects requested since the last call: the main event's,
    /// then the parallel map events', then the parallel common events',
    /// then the route commands'.
    pub fn take_sounds(&mut self) -> Vec<SoundEffect> {
        let mut sounds = self.interpreter.take_sounds();
        sounds.extend(self.parallel_events.take_sounds());
        sounds.extend(self.parallel.take_sounds());
        sounds.append(&mut self.route_sounds);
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
        event.pages.get(self.shown_page_index(event)?)
    }

    /// Index of the page `event` shows: the highest whose conditions hold
    /// ([`active_page_index`]), except for an event command 173 reached
    /// One being erased keeps the page it showed (adjusted version
    /// 323 or more: no page switch while), an
    /// erased one shows none until the map loads.
    pub fn shown_page_index(&self, event: &WolfMapEvent) -> Option<usize> {
        match self.actor_of(event) {
            Some(actor) if actor.is_erased() => None,
            Some(actor) if actor.is_erasing() => actor.page,
            _ => active_page_index(event, &self.world.variables, self.map_id),
        }
    }

    /// The actor of `event`, found by its ID.
    fn actor_of(&self, event: &WolfMapEvent) -> Option<&EventActor> {
        self.actors
            .iter()
            .find(|actor| actor.event_id == Some(event.id))
    }

    /// [`Self::actor_of`] for the map's event `index`: the actor at the same
    /// index (they are placed one per event, in order) when it is the
    /// event's, else the search by ID.
    fn actor_at(&self, index: usize, event: &WolfMapEvent) -> Option<&EventActor> {
        self.actors
            .get(index)
            .filter(|actor| actor.event_id == Some(event.id))
            .or_else(|| self.actor_of(event))
    }

    /// [`Self::shown_page_index`] for the map's event `index`.
    pub fn shown_page_index_at(&self, index: usize, event: &WolfMapEvent) -> Option<usize> {
        match self.actor_at(index, event) {
            Some(actor) if actor.is_erased() => None,
            Some(actor) if actor.is_erasing() => actor.page,
            _ => active_page_index(event, &self.world.variables, self.map_id),
        }
    }

    /// [`Self::active_page`] for the map's event `index`.
    pub fn active_page_at<'e>(
        &self,
        index: usize,
        event: &'e WolfMapEvent,
    ) -> Option<&'e WolfEventPage> {
        event.pages.get(self.shown_page_index_at(index, event)?)
    }

    /// Whether event `index` may start or be marked: not reached by
    /// command 173 (Game.exe tests in every trigger check,
    /// the command 211 marks and the parallel page).
    fn may_start(&self, index: usize) -> bool {
        self.actors
            .get(index)
            .is_none_or(|actor| !actor.is_erasing() && !actor.is_erased())
    }

    /// Applies the erases command 173 asked for (Game.exe writes the event
    /// at once; nothing reads it before these are applied): a map event of
    /// the current map starts fading ([`EventActor::erase`]). A request for
    /// the running event's own map that is no longer shown is dropped. From
    /// Ver 3.692 ([`ERASE_HALTS_ROUTE_VERSION`]) the erase also stops the
    /// event's forced route.
    fn apply_erase_requests(&mut self, events: &[WolfMapEvent]) {
        for request in std::mem::take(&mut self.world.erase_requests) {
            if request.map_id.is_some_and(|map| map != self.map_id) {
                continue;
            }
            if let Some(index) = events.iter().position(|event| event.id == request.event_id)
                && let Some(actor) = self.actors.get_mut(index)
            {
                actor.erase(request.frames);
                if self.adjusted_version >= ERASE_HALTS_ROUTE_VERSION {
                    actor.cancel_forced_route();
                }
            }
        }
    }

    /// Applies the moves command 130 asked for: the body of a map event of
    /// the current map goes to the half-tile position at once, at rest
    /// ([`EventActor::move_to`]); the event keeps its page's half-tile shift.
    /// A request naming no event of the map, or a position outside
    /// `0..=MAX_EVENT_TRANSFER_UNITS` on either axis, is dropped.
    fn apply_event_transfers(&mut self, events: &[WolfMapEvent]) {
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
    /// events.
    pub fn reset_actors(&mut self, events: &[WolfMapEvent]) {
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
    fn place_actors(&mut self, events: &[WolfMapEvent]) {
        self.pages = MapEventPages::of_events(events);
        let map_id = self.map_id;
        let variables = &self.world.variables;
        let (speed_table, tile_size) = (self.event_speed_table, self.tile_size);
        self.actors = events
            .iter()
            .map(|event| {
                let mut actor = EventActor::new(event);
                actor.body.speed_table = speed_table;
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
    fn sync_actors(&mut self, events: &[WolfMapEvent]) {
        if self.actors.len() != events.len() {
            self.place_actors(events);
        }
        if self.marks.len() != events.len() {
            self.marks = vec![false; events.len()];
        }
        let (speed_table, tile_size) = (self.event_speed_table, self.tile_size);
        for (i, event) in events.iter().enumerate() {
            let index = self.shown_page_index_at(i, event);
            if let Some(actor) = self.actors.get_mut(i) {
                actor.body.speed_table = speed_table;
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
            let Some(index) = events.iter().position(|event| event.id == id) else {
                continue;
            };
            let Some(actor) = self.actors.get_mut(index) else {
                continue;
            };
            let page_graphic = actor
                .page
                .and_then(|page| events[index].pages.get(page))
                .map_or("", |page| page.graphic_name.as_str());
            let sprite = (!saved.graphic.is_empty() && saved.graphic != page_graphic)
                .then(|| saved.graphic.clone());
            actor.restore(
                HalfPoint {
                    x: saved.position.0,
                    y: saved.position.1,
                },
                Direction::from_numpad(saved.direction),
                sprite,
            );
            if let Some(index) = saved.route_index {
                actor.restore_route_index(index);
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
    fn refresh_map_info(
        &mut self,
        player: &Player,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) {
        let size = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        let tile_size = self.tile_size;
        // Before the snapshot is borrowed: the camera's writes may read it.
        let camera = self.camera_origin(player, collision);
        let screen = self.screen_size();
        let grid = self.map_grid(collision);
        let hero_position = Self::hero_position(player);
        #[allow(clippy::cast_precision_loss)]
        let tile_px = tile_size as f32;
        let info = &mut self.world.map_info;
        info.hero = CharacterInfo {
            position: hero_position,
            quarter_pixel: quarter_pixels(player.render_position(tile_px)),
            direction: player.facing as u8,
            event: None,
            lift: self.hero.lift(tile_size),
            pattern: i32::try_from(player.animation_column()).unwrap_or(1),
            moving: player.is_moving,
            shadow: 0,
            tile_tag: i32::from(collision.tile_tag(hero_position.x, hero_position.y)),
            solid: false,
        };
        let characters = self.actors.len().min(events.len());
        info.graphics.resize_with(characters, String::new);
        for ((graphic, actor), event) in info.graphics.iter_mut().zip(&self.actors).zip(events) {
            let name = actor.sprite.as_deref().unwrap_or_else(|| {
                actor
                    .page
                    .and_then(|i| event.pages.get(i))
                    .map_or("", |page| page.graphic_name.as_str())
            });
            graphic.clear();
            graphic.push_str(name);
        }
        info.events.clear();
        info.events
            .extend(self.actors.iter().zip(events).map(|(actor, event)| {
                let page = actor.page.and_then(|i| event.pages.get(i));
                let position = actor.position();
                CharacterInfo {
                    position,
                    quarter_pixel: quarter_pixels(actor.render_position(tile_px)),
                    direction: actor.body.facing as u8,
                    event: Some(EventInfo {
                        id: event.id,
                        page: actor.page.filter(|_| page.is_some()),
                        trigger: page.map_or(0, |p| p.trigger_type),
                        range: page.map_or((0, 0), |p| (p.contact_width, p.contact_height)),
                        erased: actor.is_erased(),
                    }),
                    lift: actor.lift(tile_size),
                    pattern: if actor.body.is_moving || actor.body.walking_pose {
                        i32::try_from(actor.body.animation_column()).unwrap_or(1)
                    } else {
                        i32::from(actor.pattern)
                    },
                    moving: actor.body.is_moving,
                    shadow: page.map_or(0, |p| shadow_number(p.shadow_graphic)),
                    tile_tag: i32::from(collision.tile_tag(position.x, position.y)),
                    solid: page.is_some_and(|p| actor.is_solid(p)) && !actor.is_erased(),
                }
            }));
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
        info.map_id = self.map_id;
        info.size = (size(collision.map.width), size(collision.map.height));
        info.pages.clone_from(&self.pages);
        info.tile_size = tile_size;
        info.camera = camera;
        info.screen = screen;
        info.grid = grid;
        info.hero_full_hitbox = self.hero_full_hitbox;
        info.map_loop = self.map_loop;
        info.adjusted_version = self.adjusted_version;
    }

    /// The tiles of `collision`'s map, kept while its size and tile IDs stay
    /// the same (a map edit or a new map rebuilds them).
    fn map_grid(&mut self, collision: &MapCollision<'_>) -> Arc<MapGrid> {
        let map = collision.map;
        let size = |n: u32| i32::try_from(n).unwrap_or(i32::MAX);
        if self.grid.size != (size(map.width), size(map.height))
            || self.grid.layers != map.layer_count as usize
            || self.grid.tiles != map.tiles
            || !collision.is_tileset_of(&self.grid)
        {
            self.grid = Arc::new(collision.grid());
        }
        Arc::clone(&self.grid)
    }

    /// The visible screen's size in pixels (system variables 116 / 117, the
    /// default while a game has set none).
    fn screen_size(&self) -> (i32, i32) {
        let system = |n: u32, default: i32| match self.world.variables.system_var(n) {
            value if value > 0 => value,
            _ => default,
        };
        (
            system(SYSTEM_SCREEN_WIDTH, DEFAULT_SCREEN.0),
            system(SYSTEM_SCREEN_HEIGHT, DEFAULT_SCREEN.1),
        )
    }

    /// The camera's top-left corner on the map, in pixels: the screen
    /// centered on the hero, kept on the map, and shifted by the scroll of
    /// command 281 (pinned where a lock found it).
    fn camera_origin(&mut self, player: &Player, collision: &MapCollision<'_>) -> (i32, i32) {
        let tile = self.tile_size;
        self.apply_camera_writes();
        let screen = self.screen_size();
        #[allow(clippy::cast_precision_loss)]
        let tile_px = tile as f32;
        let (x, y) = player.render_position(tile_px);
        let map = |n: u32| i32::try_from(n).unwrap_or(i32::MAX).saturating_mul(tile);
        let map_size = (map(collision.map.width), map(collision.map.height));
        let followed = follow_camera((x + tile_px / 2.0, y + tile_px / 2.0), screen, map_size);
        let (x, y) = self.world.screen_scroll.camera(followed);
        #[allow(clippy::cast_possible_truncation)]
        let camera = (x as i32, y as i32);
        self.world.variables.camera = camera;
        self.world.variables.camera_space = CameraSpace {
            map: map_size,
            screen,
            tile,
        };
        camera
    }

    /// Hands the camera positions events wrote to system variables 104 / 105
    /// (clamped when written) to the screen scroll.
    fn apply_camera_writes(&mut self) {
        for write in self.world.variables.take_camera_writes() {
            self.world.screen_scroll.place_camera(write);
        }
    }

    /// The hero's position in half tiles: its tile, or the tile it is
    /// stepping to (Game.exe moves the position when a step starts).
    fn hero_position(player: &Player) -> HalfPoint {
        if player.is_moving {
            player.target_position()
        } else {
            player.position()
        }
    }

    /// Gives the hero and every map event their step for this tick: with
    /// [`StepUnit::Half`], Game.exe's units (the hero's and each
    /// event's, set by the page and route commands 48 / 49), hitbox and
    /// pass-through for its passability test; else whole tiles.
    fn apply_step_units(&mut self, player: &mut Player) {
        let half = self.step_unit == StepUnit::Half;
        player.step_units = half.then_some(self.hero.step_units);
        player.full_hitbox = self.hero_full_hitbox;
        for actor in &mut self.actors {
            actor.body.step_units = half.then_some(actor.step_units);
            actor.body.full_hitbox = actor.has_option(page_options::HITBOX_1X1);
        }
    }

    /// Map event `index` as the path search's obstacle table holds it.
    fn path_entity(&self, events: &[WolfMapEvent], index: usize) -> Entity {
        let event = &events[index];
        let actor = self.actors.get(index);
        let page = self.active_page_at(index, event);
        let at = actor.map_or(HalfPoint::of_tile(event.x, event.y), EventActor::position);
        Entity {
            id: i32::try_from(event.id).unwrap_or(-1),
            half: (at.x, at.y),
            hidden: page.is_none() || actor.is_none_or(EventActor::is_erased),
            pass_through: actor.is_some_and(|a| a.has_option(page_options::PASS_THROUGH)),
            has_graphic: match (actor, page) {
                (Some(actor), Some(page)) => Self::shows_graphic(actor, page),
                (None, Some(page)) => page.has_graphic(),
                _ => false,
            },
            full_hitbox: actor.is_some_and(|a| a.has_option(page_options::HITBOX_1X1)),
            fraction: actor.map_or(0, |a| a.body.pixel.0),
        }
    }

    /// The tiles map event `index` holds for the path search (spec 7.5):
    /// two columns when it stands half a tile off a column, and the row
    /// below (or two rows with the 1x1 hitbox) when it stands half a tile off
    /// a row. Empty for no such event.
    pub fn event_tiles(&self, events: &[WolfMapEvent], index: usize) -> Vec<(i32, i32)> {
        if index >= events.len() {
            return Vec::new();
        }
        find_path::footprint(&self.path_entity(events, index)).collect()
    }

    /// The hero and the map events as the path search's obstacle table
    /// holds them (spec 7.5), at the positions they have now.
    fn path_entities(&self, events: &[WolfMapEvent], player: &Player) -> Vec<Entity> {
        let mut entities = Vec::new();
        self.path_entities_into(events, player, &mut entities);
        entities
    }

    /// [`Self::path_entities`] into `entities`, which it empties first.
    fn path_entities_into(
        &self,
        events: &[WolfMapEvent],
        player: &Player,
        entities: &mut Vec<Entity>,
    ) {
        let hero = Entity {
            id: find_path::HERO,
            half: {
                let at = Self::hero_position(player);
                (at.x, at.y)
            },
            hidden: false,
            pass_through: self.hero.has_option(page_options::PASS_THROUGH),
            has_graphic: true,
            full_hitbox: self.hero_full_hitbox,
            fraction: player.pixel.0,
        };
        entities.clear();
        entities.push(hero);
        entities.extend((0..events.len()).map(|index| self.path_entity(events, index)));
    }

    /// The characters Game.exe tests a step against with half-tile
    /// movement: every map event but `except` showing a page,
    /// neither erased nor passing through, at its position; and the hero
    /// when `hero` is given. A character midway through a step holds both
    /// where it started and where it is going, so a path never leads into
    /// the back of one.
    fn unit_occupants(
        &self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        hero: Option<&Player>,
    ) -> Vec<Occupant> {
        let mut occupants = Vec::new();
        self.unit_occupants_into(events, except, hero, &mut occupants);
        occupants
    }

    /// [`Self::unit_occupants`] into `occupants`, which it empties first.
    fn unit_occupants_into(
        &self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        hero: Option<&Player>,
        occupants: &mut Vec<Occupant>,
    ) {
        occupants.clear();
        for index in (0..events.len()).filter(|&index| Some(index) != except) {
            let (Some(page), Some(actor)) = (
                events
                    .get(index)
                    .and_then(|event| self.active_page_at(index, event)),
                self.actors.get(index),
            ) else {
                continue;
            };
            if actor.is_erased() || actor.has_option(page_options::PASS_THROUGH) {
                continue;
            }
            let held = Occupant {
                at: actor.shifted_point(actor.body.position()),
                full_hitbox: actor.has_option(page_options::HITBOX_1X1),
                has_graphic: Self::shows_graphic(actor, page),
                is_hero: false,
            };
            occupants.push(held);
            if actor.body.is_moving {
                occupants.push(Occupant {
                    at: actor.shifted_point(actor.body.target_position()),
                    ..held
                });
            }
        }
        if let Some(player) = hero
            && !self.hero.has_option(page_options::PASS_THROUGH)
        {
            let held = Occupant {
                at: player.position(),
                full_hitbox: self.hero_full_hitbox,
                has_graphic: true,
                is_hero: true,
            };
            occupants.push(held);
            if player.is_moving {
                occupants.push(Occupant {
                    at: player.target_position(),
                    ..held
                });
            }
        }
    }

    /// Runs `step` with the occupants [`Self::unit_occupants_into`] lists, held in the runner's
    /// scratch buffer so that a tick takes no allocation for them.
    fn with_unit_occupants<R>(
        &mut self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        hero: Option<&Player>,
        step: impl FnOnce(&mut Self, &[Occupant]) -> R,
    ) -> R {
        let mut occupants = std::mem::take(&mut self.scratch.occupants);
        self.unit_occupants_into(events, except, hero, &mut occupants);
        let result = step(self, &occupants);
        self.scratch.occupants = occupants;
        result
    }

    /// Runs `step` with the tiles [`Self::solid_tiles_into`] lists for `except`, then `extra`,
    /// held in the runner's scratch buffer.
    fn with_solid_tiles<R>(
        &mut self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        extra: &[(i32, i32)],
        step: impl FnOnce(&mut Self, &[(i32, i32)]) -> R,
    ) -> R {
        let mut tiles = std::mem::take(&mut self.scratch.tiles);
        self.solid_tiles_into(events, except, &mut tiles);
        tiles.extend_from_slice(extra);
        let result = step(self, &tiles);
        self.scratch.tiles = tiles;
        result
    }

    /// Whether `actor` shows a graphic for `page`: a tile chip or a sheet
    /// (the page's, or route command 44's).
    fn shows_graphic(actor: &EventActor, page: &WolfEventPage) -> bool {
        page.graphic_tile_id >= 0 || !actor.sprite_name(page).is_empty()
    }

    /// Event `index` as the trigger checks see it, when its active page's
    /// trigger is one of `triggers`, it is not jumping and
    /// it has an actor; with the page's trigger.
    fn trigger_body(
        &self,
        events: &[WolfMapEvent],
        index: usize,
        triggers: &[u8],
    ) -> Option<(EventBody, u8)> {
        let page = self.active_page_at(index, events.get(index)?)?;
        let actor = self.actors.get(index)?;
        (triggers.contains(&page.trigger_type) && !actor.is_jumping() && !actor.is_erasing())
            .then(|| (EventBody::new(actor.position(), page), page.trigger_type))
    }

    /// Game.exe: an event with no graphic (no tile chip, no
    /// sheet) or passing through is "on the floor" when its tile takes a
    /// character (the tile check with direction 0, [`CollisionWorld::can_land`]
    /// on the map alone); the checks from in front, past a counter, by a
    /// bump and from the event's side pass over such an event.
    fn on_the_floor(&self, events: &[WolfMapEvent], index: usize, map: &MapCollision<'_>) -> bool {
        let (Some(event), Some(actor)) = (events.get(index), self.actors.get(index)) else {
            return true;
        };
        let Some(page) = self.active_page_at(index, event) else {
            return true;
        };
        if actor.is_solid(page) {
            return false;
        }
        if self.step_unit == StepUnit::Half {
            return map.unit_takes_character(actor.position(), actor.step_units);
        }
        let tile = if actor.body.is_moving {
            (actor.body.target_x, actor.body.target_y)
        } else {
            (actor.body.tile_x, actor.body.tile_y)
        };
        map.can_land(tile.0, tile.1)
    }

    /// Game.exe: the events, in map order, whose active page
    /// has one of `triggers` and whose area holds the hero's position (one
    /// unit wider for event touch).
    fn at_hero(&self, events: &[WolfMapEvent], player: &Player, triggers: &[u8]) -> Vec<usize> {
        let hero = Self::hero_position(player);
        (0..events.len())
            .filter(|&index| {
                self.trigger_body(events, index, triggers)
                    .is_some_and(|(body, trigger)| {
                        body.holds_hero(hero, self.hero_full_hitbox, trigger == TRIGGER_EVENT_TOUCH)
                    })
            })
            .collect()
    }

    /// Marks the events of [`Self::at_hero`].
    fn mark_at_hero(&mut self, events: &[WolfMapEvent], player: &Player, triggers: &[u8]) {
        for index in self.at_hero(events, player, triggers) {
            self.mark(index);
        }
    }

    /// Game.exe: the hero's step toward tile `target` was
    /// refused; marks every player-touch and event-touch event whose area
    /// holds it and that is not on the floor.
    fn mark_bumped(&mut self, events: &[WolfMapEvent], map: &MapCollision<'_>, target: HalfPoint) {
        let touch = [TRIGGER_PLAYER_TOUCH, TRIGGER_EVENT_TOUCH];
        for index in 0..events.len() {
            if let Some((body, _)) = self.trigger_body(events, index, &touch)
                && body.holds_bump(target, self.hero_full_hitbox)
                && !self.on_the_floor(events, index, map)
            {
                self.mark(index);
            }
        }
    }

    /// Game.exe, from the events' side: marks event `index`
    /// if its page has the event-touch trigger, it is not on the floor and
    /// the hero is within its area around `at` (where it stands, or a
    /// step it tries would take it). Returns at once while the main event
    /// runs.
    fn mark_if_touching(
        &mut self,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        player: &Player,
        index: usize,
        at: HalfPoint,
    ) {
        if self.interpreter.is_running() {
            return;
        }
        let hero = Self::hero_position(player);
        if let Some((body, _)) = self.trigger_body(events, index, &[TRIGGER_EVENT_TOUCH])
            && body.moved_to(at).touches_hero(hero, self.hero_full_hitbox)
            && !self.on_the_floor(events, index, map)
        {
            self.mark(index);
        }
    }

    /// The per-frame part of [`Self::mark_if_touching`]: each map event
    /// checks where it stands (in the map update,
    /// adjusted version 340 or more).
    /// The map update's pass over the map events (per event, in map
    /// order): each
    /// event takes its erase step (command 173,
    /// [`EventActor::step_erase`]), moves ([`Self::move_actor`]), checks
    /// for the hero where it stands (event touch), then runs its
    /// parallel page unless command 173 reached it. Its flash
    /// and shake step after it moves. Autonomous movement waits while the main event runs
    /// (system variable 13) unless command 230 let events move.
    /// Returns the first map transfer a parallel page asked
    /// for.
    fn update_map_events(
        &mut self,
        player: &Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        control: ControlInput,
    ) -> Option<InterpreterSignal> {
        let mut shown = std::mem::take(&mut self.scratch.parallel);
        shown.clear();
        shown.extend(
            events
                .iter()
                .enumerate()
                .filter_map(|(index, event)| self.parallel_page(index, event))
                .map(|page| (page.event_id, page.page)),
        );
        self.parallel_events
            .keep_where(|id, page| shown.contains(&(id, page)));
        // A transition that holds the events freezes the characters' routes
        // too (Game.exe leaves the event loop while the freeze flag is set).
        let autonomous = (self.world.events_move_during_main || !self.interpreter.is_running())
            && !self
                .world
                .screen_transition
                .holds_events(&self.world.transition);
        let mut transfer = None;
        for (index, event) in events.iter().enumerate() {
            if index < self.actors.len() {
                self.actors[index].step_erase();
                self.move_actor(index, player, events, map, autonomous, None);
                self.actors[index].body.tick_walking_pose();
                self.actors[index].effects.tick();
                let at = self.actors[index].position();
                self.mark_if_touching(events, map, player, index, at);
            }
            if let Some(&(_, page_index)) = shown.iter().find(|(id, _)| *id == event.id)
                && self.may_start(index)
                && let Some(page) = event.pages.get(page_index)
                && let Some(signal) = self.parallel_events.run_page(
                    &ParallelPage {
                        event_id: event.id,
                        page: page_index,
                        commands: &page.commands,
                    },
                    control,
                    &mut self.world,
                    self.map_id,
                )
            {
                transfer.get_or_insert(signal);
            }
            self.apply_erase_requests(events);
            self.apply_event_transfers(events);
            self.apply_character_effects(events);
        }
        self.scratch.parallel = shown;
        transfer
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
            self.may_start(index)
                && (self.marks.get(index).copied().unwrap_or(false)
                    || self
                        .active_page_at(index, event)
                        .is_some_and(|page| page.trigger_type == TRIGGER_AUTORUN))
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
    /// main event is free, Game.exe starts the first marked event by map
    /// index with its active page, and only if none is marked
    /// the first autorun common event whose condition holds. An autorun
    /// event's mark is not cleared when it starts, so it starts again each
    /// time it ends while its page is shown. Events command 173 reached are skipped. The hero's
    /// action-key and touch marks compete with these by map order, see
    /// [`Self::find_marked_event`].
    pub fn find_autorun_event(&self, events: &[WolfMapEvent]) -> Option<usize> {
        events.iter().enumerate().position(|(index, event)| {
            self.may_start(index)
                && self
                    .active_page_at(index, event)
                    .is_some_and(|page| page.trigger_type == TRIGGER_AUTORUN)
        })
    }

    /// The parallel page `event` (the map's event `index`) shows, if its active page has the
    /// parallel trigger and the event may start.
    fn parallel_page<'e>(&self, index: usize, event: &'e WolfMapEvent) -> Option<ParallelPage<'e>> {
        if !self.may_start(index) {
            return None;
        }
        let page_index = self.shown_page_index_at(index, event)?;
        let page = event.pages.get(page_index)?;
        (page.trigger_type == TRIGGER_PARALLEL).then_some(ParallelPage {
            event_id: event.id,
            page: page_index,
            commands: &page.commands,
        })
    }

    /// Advances one 60 Hz tick. Returns the main event's signal, if any, or
    /// else a parallel common event's map transfer; on
    /// [`InterpreterSignal::MapTransfer`] the host moves the player (and sets
    /// [`Self::map_id`]), and the event resumes on the next tick.
    ///
    /// Order, as Game.exe's map frame runs it for an adjusted version of
    /// 231 or more:
    /// 1. system variable 13 is set from the main event; the screen shake
    ///    and the map's zoom advance; then the map update visits the map
    ///    events in map order: each moves (its step, forced route, and the
    ///    page's move type, which waits while a main event runs unless
    ///    command 230 allowed it), checks for the hero where a refused or
    ///    ranged step leads and (event touch) where it stands, then runs its
    ///    parallel page ([`Self::update_map_events`]);
    /// 2. the hero's movement half ([`Self::move_hero`]),
    ///    then its flash and shake;
    /// 3. the main event ([`Self::run_main_event`]); an open
    ///    message or choice window holds it without seeing the presses;
    /// 4. the parallel common events (list; each
    ///    sees the tick's presses);
    /// 5. routes events gave (command 201) start, then the hero's input half
    ///    ([`Self::steer_hero`]), then the choice and
    ///    message windows take the tick's press:
    ///    the press that closes a window never reaches the action key;
    /// 6. pictures advance ([`crate::picture::Pictures::tick`]), so a move
    ///    started this tick takes its first step this tick; then the screen
    ///    tone and flash; then the transition of
    ///    command 162 counts down.
    pub fn tick(
        &mut self,
        player: &mut Player,
        input: &InputSnapshot,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        self.world.screen_scroll.begin_frame();
        // Game.exe zeroes its command counter (system variable 108) here.
        self.world.variables.frame_commands = 0;
        self.world.basic_key_reads = BasicKeyReads::default();
        self.world.mouse_polled = false;
        self.sync_actors(events);
        self.sync_hero_variables(player);
        self.sync_mouse_variables(input);
        self.apply_step_units(player);
        self.refresh_map_info(player, events, collision);
        self.world.pictures.set_camera(self.world.variables.camera);
        let repeat = RepeatSettings::from_system(
            |n| self.world.variables.system_var(n),
            self.world.frame_step,
        );
        let control = self.keys.advance(input, &repeat);
        // What the parallel interpreters read: the same keys, and the tap walk's step as held.
        // The hero, the windows and the main event keep `control`.
        let read_control = self.read_keys.advance(&self.with_walk_key(*input), &repeat);
        let active = i32::from(self.interpreter.is_running());
        let scope = trigger_scope(self.map_id);
        self.world
            .variables
            .set_int(scope, SYSTEM_EVENT_ACTIVE, active);
        self.world.screen_shake.tick();
        self.world.map_zoom.tick();
        self.world.screen_scroll.tick();
        let map_parallel = self.update_map_events(player, events, collision, read_control);
        let steering = self.hero_direction(control);
        self.move_hero(player, steering, events, collision);
        self.refresh_map_info(player, events, collision);
        let mut running = std::mem::take(&mut self.world.routes_running);
        self.routes_running_into(events, &mut running);
        self.world.routes_running = running;
        // An open message or choice window takes its answer after the
        // hero's input, not here.
        let prompt_open = self.interpreter.has_prompt();
        let main_control = if prompt_open {
            control.without_presses()
        } else {
            control
        };
        self.apply_close_message();
        let signal = self.run_main_event(main_control, player, events);
        self.update_message_showing();
        self.apply_erase_requests(events);
        self.apply_event_transfers(events);
        self.apply_character_effects(events);
        self.apply_character_changes(player, events, collision);
        // A load stops the frame's other interpreters.
        let loaded = matches!(signal, Some(InterpreterSignal::GameLoaded { .. }));
        if loaded {
            self.purge_execution_state();
        }
        let common_parallel = if loaded {
            None
        } else {
            self.parallel
                .tick(read_control, &mut self.world, self.map_id)
        };
        self.apply_erase_requests(events);
        self.apply_event_transfers(events);
        self.apply_character_effects(events);
        self.apply_character_changes(player, events, collision);
        self.apply_close_message();
        let background = map_parallel.or(common_parallel);
        self.start_move_routes(player, events, collision);
        self.apply_start_requests(events);
        // The next event started in the main event's step; one
        // still waiting (left over at the frame limit, or marked by a
        // parallel event) holds the hero too.
        let busy = self.main_event_pending(events);
        self.steer_hero(player, busy, control, events, collision);
        // The choice and message windows close on
        // the press after the hero's input: the closing press never reaches
        // the action-key check, and the event goes on next tick.
        if prompt_open {
            self.interpreter.answer_prompt(control, &self.world);
        }
        let mut running = std::mem::take(&mut self.world.routes_running);
        self.routes_running_into(events, &mut running);
        self.world.routes_running = running;
        self.update_message_showing();
        // The choice window's cursor row, or -1 without one.
        let cursor = self
            .interpreter
            .choices()
            .map_or(NO_CHOICE_CURSOR, |prompt| {
                i32::try_from(prompt.cursor).unwrap_or(i32::MAX)
            });
        self.world
            .variables
            .system
            .insert(SYSTEM_CHOICE_CURSOR, cursor);
        let frame_step = self.world.frame_step.max(1);
        self.world
            .pictures
            .tick_measured_by(self.world.metrics.get(), frame_step);
        self.world.screen_tone.tick_by(frame_step);
        // The transition countdown after the windows.
        self.world.screen_transition.tick_by(frame_step);
        // A camera written late in the frame shows in the host's view.
        self.apply_camera_writes();
        if takes_the_host(signal.as_ref()) {
            signal
        } else {
            background.or(signal)
        }
    }

    /// Leaves every interpreter idle after a game load (command 220): the
    /// main event's call stack, the parallel common events' runs and the
    /// parallel map events' runs, and the start marks and reservations
    /// (commands 210 / 211). A saved game never resumes mid-command or
    /// mid-subroutine, and a parallel event's run is not part of it.
    pub fn purge_execution_state(&mut self) {
        self.interpreter.purge();
        self.parallel.purge();
        self.parallel_events.clear();
        self.marks.fill(false);
        self.world.reserved_common_event = None;
        self.world.start_requests.clear();
    }

    /// Makes the parallel interpreters' key reads (command 123, basic keys, device 0: the
    /// "held" reads and the pressed / released edges that follow them) see `direction` as held
    /// from the next [`Self::tick`] on, `None` for no feed. An `EASYWolf` host rule, not Game.exe
    /// behaviour: the host feeds the direction of the hero's step while a tap walk runs, so a map
    /// event waiting for "any direction" ends as it does for a player on the keys.
    ///
    /// Only the map events' and the common events' parallel pages read it. The hero's own input,
    /// the message and choice windows and the main event keep the host's input: the walk does not
    /// drive itself, and the main event cannot run during a tap walk (one starting ends it).
    /// Everything but the four direction keys is as the host's input.
    pub fn set_walk_key(&mut self, direction: Option<Direction>) {
        self.walk_key = direction;
    }

    /// `input` with the walk's direction key held, if there is one.
    fn with_walk_key(&self, mut input: InputSnapshot) -> InputSnapshot {
        match self.walk_key {
            Some(Direction::Up) => input.up = true,
            Some(Direction::Down) => input.down = true,
            Some(Direction::Left) => input.left = true,
            Some(Direction::Right) => input.right = true,
            _ => {}
        }
        input
    }

    /// Closes the main event's message if a command 105 asked for it:
    /// there is one message window, whichever event opened it.
    fn apply_close_message(&mut self) {
        if std::mem::take(&mut self.world.close_message_request) {
            self.interpreter.force_close_message();
        }
    }

    /// Restarts the game state (command 174): every event stops and
    /// the variables, pictures, party, screen effects and saved settings of
    /// the events return to their boot values. What the host configured (the
    /// common events, the system settings it set, the saves, the tile size)
    /// stays; so do the databases, which the host reloads.
    pub fn reset_game(&mut self) {
        self.interpreter = EventInterpreter::new();
        self.parallel = ParallelCommonEvents::new();
        self.parallel_events = ParallelMapEvents::new();
        self.hero = EventActor::hero();
        self.follower_actors = std::array::from_fn(|_| EventActor::hero());
        self.actors.clear();
        self.marks.clear();
        self.keys = KeyTracker::NONE;
        self.read_keys = KeyTracker::NONE;
        self.walk_key = None;
        self.route_sounds.clear();
        self.world.reset_game();
    }

    /// Sets system variable 12 "Message Showing?" from the open
    /// message: Game.exe reads it live, so the parallel events
    /// see a message from the tick it opens until the tick it closes. Only
    /// `MessageWindow::update` writes it: a choice prompt does
    /// not.
    fn update_message_showing(&mut self) {
        let showing = self.interpreter.message().is_some();
        self.world
            .variables
            .system
            .insert(SYSTEM_MESSAGE_SHOWING, i32::from(showing));
    }

    /// Runs the main event, or starts one: the first marked or autorun map
    /// event in map order ([`Self::find_marked_event`]), else an autorun
    /// common event. A started event's mark is cleared.
    ///
    /// Game.exe chains in the same frame: the end marker clears the
    /// interpreter's list and its loop checks for a marked event again
    /// at once, which first brings every page up to date (per event, when
    /// commands have run) and starts the next
    /// event. So the runner starts events until one does not end at once
    /// (or asks the host for a transfer), and returns the last signal. An
    /// autorun page that ends at once restarts until its commands hide it;
    /// Game.exe stops a frame at 5,000,000 commands (an error
    /// window, then a 3-frame wait), the runner at [`FRAME_COMMAND_LIMIT`]
    /// commands of the main event ([`Self::frame_command_limit`]).
    fn run_main_event(
        &mut self,
        control: ControlInput,
        player: &Player,
        events: &[WolfMapEvent],
    ) -> Option<InterpreterSignal> {
        let first = self.interpreter.executed();
        let mut signal = if self.interpreter.is_running() {
            let scope = self.interpreter.scope();
            let signal = self.interpreter.resume(control, &mut self.world);
            self.end_main_event(scope, events);
            signal
        } else {
            None
        };
        while !self.interpreter.is_running()
            && !takes_the_host(signal.as_ref())
            && self.interpreter.executed().saturating_sub(first) < self.frame_command_limit
        {
            let Some(started) = self.start_next(player, events) else {
                break;
            };
            signal = started.or(signal);
        }
        signal
    }

    /// starts the common event command 211 reserved, else the
    /// first marked or autorun map event in map order
    /// ([`Self::find_marked_event`], its mark cleared), else an autorun
    /// common event, and runs it until it first needs the host. `None` if
    /// nothing starts; else the signal it gave.
    ///
    /// The reservation is cleared as it starts, and
    /// (adjusted version 340 or more) so are the marks of every
    /// event whose page has the action-key, player-touch or event-touch
    /// trigger: a press or touch waiting to start is dropped. The reserved
    /// event runs with no map event (-1 after an end marker).
    /// A reservation naming no common event starts nothing (Game.exe reads
    /// past its list; provisional).
    ///
    /// A map event started with any trigger but autorun turns toward the
    /// hero first ([`EventActor::turn_on_start`]).
    fn start_next(
        &mut self,
        player: &Player,
        events: &[WolfMapEvent],
    ) -> Option<Option<InterpreterSignal>> {
        self.apply_erase_requests(events);
        self.apply_event_transfers(events);
        self.apply_character_effects(events);
        self.apply_start_requests(events);
        if let Some(id) = self.world.reserved_common_event.take() {
            let hero_triggers = [
                TRIGGER_ACTION_KEY,
                TRIGGER_PLAYER_TOUCH,
                TRIGGER_EVENT_TOUCH,
            ];
            for (index, event) in events.iter().enumerate() {
                let trigger = self
                    .active_page_at(index, event)
                    .map(|page| page.trigger_type);
                if trigger.is_some_and(|t| hero_triggers.contains(&t))
                    && let Some(mark) = self.marks.get_mut(index)
                {
                    *mark = false;
                }
            }
            let event = Rc::clone(self.world.common_events.get(id)?);
            self.interpreter
                .start_common(trigger_scope(self.map_id), &event);
            return Some(self.interpreter.resume(ControlInput::NONE, &mut self.world));
        }
        if let Some(index) = self.find_marked_event(events) {
            if let Some(mark) = self.marks.get_mut(index) {
                *mark = false;
            }
            let event = events.get(index)?;
            let autorun = self
                .active_page_at(index, event)
                .is_some_and(|page| page.trigger_type == TRIGGER_AUTORUN);
            if !autorun && let Some(actor) = self.actors.get_mut(index) {
                actor.turn_on_start(
                    Self::hero_position(player),
                    self.character_settings.diagonal_sprites,
                );
            }
            let scope = EventScope {
                map_id: self.map_id,
                event_id: event.id,
            };
            let signal = self.start(event);
            self.end_main_event(Some(scope), events);
            return Some(signal);
        }
        self.start_autorun()
    }

    /// The marks command 211 asked for: each named map event that shows a
    /// page (a page's command list always holds Game.exe's end marker) and
    /// is not being erased is marked to start.
    fn apply_start_requests(&mut self, events: &[WolfMapEvent]) {
        for id in std::mem::take(&mut self.world.start_requests) {
            if let Some(index) = events.iter().position(|event| event.id == id)
                && self.active_page_at(index, &events[index]).is_some()
                && self.may_start(index)
            {
                self.mark(index);
            }
        }
    }

    /// Game.exe's end marker for the main event: once the main
    /// event that ran `scope` has ended, the map event of that ID on the
    /// current map puts back the facing it saved when it turned toward the
    /// hero ([`EventActor::restore_facing`]).
    fn end_main_event(&mut self, scope: Option<EventScope>, events: &[WolfMapEvent]) {
        if self.interpreter.is_running() {
            return;
        }
        let Some(id) = scope
            .map(|scope| scope.event_id)
            .filter(|&id| id != NO_MAP_EVENT)
        else {
            return;
        };
        if let Some(index) = events.iter().position(|event| event.id == id)
            && let Some(actor) = self.actors.get_mut(index)
        {
            actor.restore_facing();
        }
    }

    /// The hero's movement half (Game.exe, before the main
    /// event): a step under way advances, also while an event runs
    /// (Game.exe's character step has no such check), or the hero follows its forced route;
    /// a hero that arrives on a tile while no event runs marks the
    /// player-touch events whose area holds it (trigger 3),
    /// and every tick it is on a tile, the event-touch ones (trigger 4).
    fn move_hero(
        &mut self,
        player: &mut Player,
        steering: Option<Direction>,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        let (was_moving, from) = (player.is_moving, player.position());
        // A step the hero committed on the tick it arrived, which a released key (or a key no
        // longer allowed) leaves unsteered, is taken back before it runs a tick.
        player.begin_tick(self.hero.has_forced_route() || steering.is_some());
        if self.hero.has_forced_route() {
            self.tick_hero(player, events, map);
        } else {
            player.advance_step_by(self.world.frame_step);
        }
        self.tick_followers(player, events, map);
        player.tick_walking_pose_by(self.world.frame_step);
        self.hero.effects.tick();
        let arrived = was_moving && player.position() != from;
        if self.interpreter.is_running() {
            return;
        }
        if arrived {
            self.mark_at_hero(events, player, &[TRIGGER_PLAYER_TOUCH]);
        }
        // The touch check marks trigger 4 every frame the hero is on a tile.
        if !player.is_moving {
            self.mark_at_hero(events, player, &[TRIGGER_EVENT_TOUCH]);
        }
    }

    /// The direction `control` walks the hero in by the settled code of settings byte 2's mode,
    /// with the directions command 126 disabled for movement taken out.
    fn hero_direction(&self, control: ControlInput) -> Option<Direction> {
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
    fn steer_hero(
        &mut self,
        player: &mut Player,
        busy: bool,
        control: ControlInput,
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
        let bumped = if self.step_unit == StepUnit::Half {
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
                player.walk_toward(direction, &world)
            })
        } else {
            self.with_solid_tiles(events, None, &[], |this, occupied| {
                let world = WithOccupants {
                    world: map,
                    occupied,
                };
                let world = NoClip {
                    world: &world,
                    enabled: this.world.no_clip,
                };
                player.walk_toward(direction, &world)
            })
        };
        if let Some(target) = bumped {
            self.mark_bumped(events, map, target);
        }
        if control.pressed.action && !player.is_moving {
            self.mark_action_events(events, map, player);
        }
    }

    /// For a host that walks the hero along a route of its own: runs the bump
    /// check of [`Self::steer_hero`] for the hero's last route step when the
    /// map or a character refused it, so that a walk ending against a tile
    /// the player-touch and event-touch events cover (see
    /// [`Self::mark_bumped`]) starts them as a held direction key does. The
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

    /// Game.exe's action-key check marks
    /// every action-key event whose area holds the hero
    /// marks the first, in map order, whose area holds the position in
    /// front ([`contact::faced`]) and that is not on the floor. With none
    /// and a counter tile there (flag `0x80` on any layer), it
    /// marks the first such event past the counter instead
    /// ([`contact::past_counter`]).
    fn mark_action_events(
        &mut self,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        player: &Player,
    ) {
        for index in self.action_targets(events, map, player) {
            self.mark(index);
        }
    }

    /// The events the action key would mark for a hero standing and facing
    /// as `player` does, in the order it marks them, each once, without
    /// marking anything: the action-key events whose area holds the hero,
    /// then the first in front, or past a counter (see
    /// [`Self::mark_action_events`], which marks exactly these). Does not
    /// look at the main event, the key permissions or whether the hero is
    /// at rest; the caller asks for a hero that could press.
    pub fn action_targets(
        &self,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        player: &Player,
    ) -> Vec<usize> {
        let mut targets = self.at_hero(events, player, &[TRIGGER_ACTION_KEY]);
        let facing = player.facing;
        let front = contact::faced(
            Self::hero_position(player),
            facing,
            self.step_unit,
            self.hero_full_hitbox,
        );
        let sideways = contact::is_sideways(facing);
        let hitbox = self.hero_full_hitbox;
        let first = |holds: &dyn Fn(&EventBody) -> bool| {
            (0..events.len()).find(|&index| {
                self.trigger_body(events, index, &[TRIGGER_ACTION_KEY])
                    .is_some_and(|(body, _)| holds(&body))
                    && !self.on_the_floor(events, index, map)
            })
        };
        let ahead = first(&|body| body.holds_faced(front, hitbox, sideways)).or_else(|| {
            // Game.exe reads Game.dat settings byte 8 itself: six half
            // positions with "0.5 Tile", the one tile with "1 Tile".
            let counter = if self.step_unit == StepUnit::Half {
                map.has_counter_near(front)
            } else {
                let (tx, ty) = front.tile();
                map.has_counter(tx, ty)
            };
            let past = contact::past_counter(front, facing);
            counter
                .then(|| first(&|body| body.holds_past_counter(past)))
                .flatten()
        });
        if let Some(index) = ahead
            && !targets.contains(&index)
        {
            targets.push(index);
        }
        targets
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

    /// One frame of actor `index`, if its event shows a page
    /// ([`EventActor::tick`]), blocked by the map, the player (its tile and
    /// step target) and the other solid actors.
    fn move_actor(
        &mut self,
        index: usize,
        player: &Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        autonomous: bool,
        start: Option<MoveRoute>,
    ) {
        let page = events
            .get(index)
            .and_then(|event| self.active_page_at(index, event));
        // A forced route belongs to the character, not to its page:
        // an event showing none still steps it. Everything else about a
        // pageless event stands still.
        if page.is_none() && start.is_none() && !self.actors[index].has_forced_route() {
            return;
        }
        // An actor the tick leaves where it is, or whose move timer has not
        // run out, reads no obstacles: skip building the tables of them.
        let frame_step = self.world.frame_step;
        if start.is_none() && !self.actors[index].needs_route_world(page, autonomous, frame_step) {
            self.actors[index].tick_without_world(page, autonomous, frame_step);
            return;
        }
        let leader = (player.tile_x, player.tile_y);
        if self.step_unit == StepUnit::Half {
            self.with_unit_occupants(events, Some(index), Some(player), |this, occupants| {
                let world = UnitOccupants {
                    world: map,
                    occupants,
                    mover_is_hero: false,
                    mover_has_graphic: page
                        .is_some_and(|page| Self::shows_graphic(&this.actors[index], page)),
                };
                this.tick_actor(index, page, player, events, map, &world, autonomous, start);
            });
        } else {
            let behind = [leader, (player.target_x, player.target_y)];
            self.with_solid_tiles(events, Some(index), &behind, |this, occupied| {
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
        if let Some(attempt) = self.actors[index].take_step_attempt()
            && (attempt.refused || ranged)
        {
            self.mark_if_touching(events, map, player, index, attempt.target);
        }
    }

    /// One frame of actor `index` showing `page` (none: only its forced
    /// route), its steps tested against `world`.
    #[allow(clippy::too_many_arguments)]
    fn tick_actor<C: CollisionWorld>(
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
        let mut entities = std::mem::take(&mut self.scratch.entities);
        self.path_entities_into(events, player, &mut entities);
        let context = RouteContext {
            map,
            world,
            leader: (player.tile_x, player.tile_y),
            hero: Self::hero_position(player),
            settings: self.character_settings,
            map_loop: self.map_loop,
            adjusted_version: self.adjusted_version,
            entities: &entities,
            frame_step: self.world.frame_step,
            tile_size: self.tile_size,
            followers: &player.followers,
        };
        let scope = EventScope {
            map_id: self.map_id,
            event_id: events[index].id,
        };
        let mut host = RouteWorld::new(&mut self.world, &mut self.route_sounds, scope);
        match (start, page) {
            (Some(request), _) => self.actors[index].start_forced_route(
                request.route,
                request.common_event,
                &context,
                &mut host,
            ),
            (None, Some(page)) => self.actors[index].tick(page, &context, &mut host, autonomous),
            (None, None) => self.actors[index].tick_forced(&context, &mut host),
        }
        self.scratch.entities = entities;
    }

    /// The hero, or the map event with the target's ID if it is on the
    /// map.
    fn character_mut(
        &mut self,
        target: RouteTarget,
        events: &[WolfMapEvent],
    ) -> Option<&mut EventActor> {
        match target {
            RouteTarget::Hero => Some(&mut self.hero),
            RouteTarget::Event(id) => events
                .iter()
                .position(|event| event.id == id)
                .and_then(|index| self.actors.get_mut(index)),
            RouteTarget::Follower(k) => self.follower_actors.get_mut(k),
        }
    }

    /// Hands the routes of command 201 to their characters, each of which
    /// runs its first pass at once ([`EventActor::start_forced_route`]). A map event that is not on the map takes none.
    fn start_move_routes(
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

    /// Applies the settings command 290 changed on characters,
    /// on the hero or a map event on the map (others take none): pixel
    /// movement tested in half tiles against the map and the other
    /// characters (as Game.exe with one-unit steps, whatever
    /// [`Self::step_unit`]), the others at once. Not modelled: a mover's own
    /// pass-through, which the engine's steps do not model either.
    fn apply_character_changes(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        self.apply_hero_writes(player);
        for request in std::mem::take(&mut self.world.character_changes) {
            if let RouteTarget::Follower(k) = request.target {
                // Route settings and the facing; the rest of command 290 is
                // not modelled on followers.
                if let Some(actor) = self.follower_actors.get_mut(k) {
                    change_settings(actor, &request.change);
                }
                if let (CharacterChange::Facing(facing), Some(follower)) =
                    (&request.change, player.followers.get_mut(k))
                {
                    follower.facing = *facing;
                }
                continue;
            }
            let index = match request.target {
                RouteTarget::Hero => None,
                RouteTarget::Follower(_) => continue,
                RouteTarget::Event(id) => match events.iter().position(|event| event.id == id) {
                    Some(index) if index < self.actors.len() => Some(index),
                    _ => continue,
                },
            };
            if let CharacterChange::PixelMove { x, y } = request.change {
                self.pixel_move(index, x, y, player, events, map);
                continue;
            }
            match index {
                None => {
                    // The hero is party slot 0, so its sheet is the leader's
                    // (as with route command 44).
                    if let CharacterChange::Graphic(name) = &request.change {
                        self.world.party.set(1, name);
                        continue;
                    }
                    change_settings(&mut self.hero, &request.change);
                    change_body(player, &request.change);
                }
                Some(index) => {
                    let actor = &mut self.actors[index];
                    change_settings(actor, &request.change);
                    change_body(&mut actor.body, &request.change);
                }
            }
        }
        self.sync_hero_variables(player);
    }

    /// Shows the player's fields to the character variables
    /// (`9180000..=9180009`).
    fn sync_hero_variables(&mut self, player: &Player) {
        let position = player.position();
        self.world.variables.hero = HeroFields {
            tile: (player.tile_x, player.tile_y),
            position: (position.x, position.y),
            height: self.hero.height,
            facing: i32::from(player.facing as u8),
            pixel: player.pixel,
        };
        self.world
            .variables
            .system
            .insert(SYSTEM_HERO_MOVING, i32::from(player.is_moving));
    }

    /// Shows the pointer to system variables 71 / 72, "Mouse X / Y".
    fn sync_mouse_variables(&mut self, input: &InputSnapshot) {
        let system = &mut self.world.variables.system;
        system.insert(SYSTEM_MOUSE_X, input.mouse.x);
        system.insert(SYSTEM_MOUSE_Y, input.mouse.y);
        self.world.variables.add_mouse_wheel(input.mouse.wheel);
    }

    /// Applies the writes events made to the hero's character variables:
    /// the facing, and the pixel offset set as it is (not moved to, as
    /// command 290's pixel movement does).
    fn apply_hero_writes(&mut self, player: &mut Player) {
        for write in self.world.variables.take_hero_writes() {
            match write {
                HeroWrite::Facing(facing) => player.facing = facing,
                HeroWrite::PixelX(x) => player.pixel.0 = x,
                HeroWrite::PixelY(y) => player.pixel.1 = y,
            }
        }
    }

    /// Moves the hero (`index` `None`) or map event `index` by `(x, y)`
    /// pixels ([`Player::pixel_move`]).
    fn pixel_move(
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
                    .is_some_and(|page| Self::shows_graphic(&self.actors[index], page));
                let occupants = self.unit_occupants(events, Some(index), Some(player));
                let world = UnitOccupants {
                    world: map,
                    occupants: &occupants,
                    mover_is_hero: false,
                    mover_has_graphic: has_graphic,
                };
                self.actors[index].body.pixel_move(x, y, tile_size, &world);
            }
        }
    }

    /// Starts the flashes and shakes command 290 gave characters;
    /// Game.exe sets them at once, and nothing steps them in between. A map
    /// event that is not on the map takes none.
    fn apply_character_effects(&mut self, events: &[WolfMapEvent]) {
        for request in std::mem::take(&mut self.world.character_effects) {
            if let Some(actor) = self.character_mut(request.target, events) {
                actor.effects.apply(request.effect);
            }
        }
    }

    /// Moves the hero along its forced route, blocked by the map and the
    /// solid events.
    fn tick_hero(&mut self, player: &mut Player, events: &[WolfMapEvent], map: &MapCollision<'_>) {
        if self.hero.has_forced_route() {
            self.step_hero(player, events, map, None);
        }
    }

    /// One pass of the hero's route runner: its next frame, or, with
    /// `start`, the pass command 201's setter runs on the route it installs
    /// ([`EventActor::start_forced_route`]). Steps are tested against the
    /// map and the solid events.
    fn step_hero(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        start: Option<MoveRoute>,
    ) {
        if self.step_unit == StepUnit::Half {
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
            self.with_solid_tiles(events, None, &[], |this, occupied| {
                let world = WithOccupants {
                    world: map,
                    occupied,
                };
                this.step_hero_with(player, events, map, &world, start);
            });
        }
    }

    /// [`Self::step_hero`] against `world`.
    fn step_hero_with<C: CollisionWorld>(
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
            adjusted_version: self.adjusted_version,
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
        match start {
            Some(request) => self.hero.start_forced_route(
                request.route,
                request.common_event,
                &context,
                &mut host,
            ),
            None => self.hero.tick_hero(&context, &mut host),
        }
        std::mem::swap(&mut self.hero.body, player);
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
    fn tick_followers(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) {
        for k in 0..FOLLOWER_COUNT {
            if self.follower_actors[k].has_forced_route() {
                self.step_follower(k, player, events, map, None);
            }
        }
    }

    /// One pass of follower `k`'s route runner, as [`Self::step_hero`] does
    /// the hero's; steps are tested against the map and the solid events.
    /// The follower is led by its route while it runs, and trails the hero
    /// again once it ends.
    fn step_follower(
        &mut self,
        k: usize,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        start: Option<MoveRoute>,
    ) {
        if self.step_unit == StepUnit::Half {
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
            self.with_solid_tiles(events, None, &[], |this, occupied| {
                let world = WithOccupants {
                    world: map,
                    occupied,
                };
                this.step_follower_with(k, player, events, map, &world, start);
            });
        }
    }

    /// [`Self::step_follower`] against `world`.
    fn step_follower_with<C: CollisionWorld>(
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
            adjusted_version: self.adjusted_version,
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
        let actor = &mut self.follower_actors[k];
        actor.body.step_units = player.step_units;
        actor.body.full_hitbox = player.full_hitbox;
        actor.body.speed_table = player.speed_table;
        actor.body.tile_size = player.tile_size;
        player.followers[k].lend_to(&mut actor.body);
        match start {
            Some(request) => {
                actor.start_forced_route(request.route, request.common_event, &context, &mut host);
            }
            None => actor.tick_hero(&context, &mut host),
        }
        player.followers[k].take_from(&actor.body);
        player.followers[k].routed = actor.has_forced_route();
        self.scratch.entities = entities;
    }

    /// The characters running a forced route.
    fn routes_running_into(&self, events: &[WolfMapEvent], running: &mut Vec<RouteTarget>) {
        let hero = self.hero.has_forced_route().then_some(RouteTarget::Hero);
        let followers = self
            .follower_actors
            .iter()
            .enumerate()
            .filter(|(_, actor)| actor.has_forced_route())
            .map(|(k, _)| RouteTarget::Follower(k));
        let events = self
            .actors
            .iter()
            .zip(events)
            .filter(|(actor, _)| actor.has_forced_route())
            .map(|(_, event)| RouteTarget::Event(event.id));
        running.clear();
        running.extend(hero.into_iter().chain(followers).chain(events));
    }

    /// Tiles of the events the player cannot walk through: those whose
    /// active page shows a graphic (a character sheet or a tile chip) and is
    /// not "Pass-Through", where they stand and where they are stepping to.
    /// Events with no graphic are walked over.
    pub fn solid_event_tiles(&self, events: &[WolfMapEvent]) -> Vec<(i32, i32)> {
        let mut tiles = Vec::new();
        self.solid_tiles_into(events, None, &mut tiles);
        tiles
    }

    /// [`Self::solid_event_tiles`] without event `except`, into `tiles`, which it empties first.
    fn solid_tiles_into(
        &self,
        events: &[WolfMapEvent],
        except: Option<usize>,
        tiles: &mut Vec<(i32, i32)>,
    ) {
        tiles.clear();
        for (index, event) in events.iter().enumerate() {
            let Some(page) = self
                .active_page_at(index, event)
                .filter(|_| Some(index) != except)
            else {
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

/// A character's [`RouteHost`] in the runner's world: variables resolve
/// for `scope` (a map event's self variables are its own) and, for a route a
/// common event issued, its common self variables ([`MoveRoute::common_event`]),
/// random values
/// come from the world's source, sprites from the system database, and
/// sound effects go to the runner's queue.
struct RouteWorld<'a> {
    variables: &'a mut VariableStore,
    common_selves: &'a CommonSelves,
    random: SharedRandom,
    databases: &'a Databases,
    sounds: &'a mut Vec<SoundEffect>,
    scope: EventScope,
}

impl<'a> RouteWorld<'a> {
    fn new(world: &'a mut EventWorld, sounds: &'a mut Vec<SoundEffect>, scope: EventScope) -> Self {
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
const CHARACTER_SPRITE_TYPE: i32 = 8;

impl RouteHost for RouteWorld<'_> {
    fn random(&mut self) -> u32 {
        self.random.roll()
    }

    fn value(&self, raw: i32) -> i32 {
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

/// Pixels per tile unless the host says otherwise.
const DEFAULT_TILE_SIZE: i32 = 16;
/// The screen of a game whose system variables 116 / 117 were never set.
const DEFAULT_SCREEN: (i32, i32) = (320, 240);

/// The route settings of a command 290 change (types 10..=16 and 50).
fn change_settings(actor: &mut EventActor, change: &CharacterChange) {
    match change {
        CharacterChange::Graphic(name) => actor.sprite = Some(name.clone()),
        CharacterChange::Option { option, on } => {
            if *on {
                actor.options |= *option;
            } else {
                actor.options &= !*option;
            }
        }
        CharacterChange::MoveSpeed(speed) => actor.move_speed = *speed,
        CharacterChange::MoveFrequency(frequency) => actor.move_frequency = *frequency,
        CharacterChange::Opacity(opacity) => actor.opacity = *opacity,
        _ => {}
    }
}

/// The body's part of a command 290 change (types 8 and 9) and of the
/// party operation "Warp All Followers to Leader".
fn change_body(body: &mut Player, change: &CharacterChange) {
    match change {
        CharacterChange::WalkingPose(on) => body.walking_pose = *on,
        CharacterChange::Facing(facing) => body.facing = *facing,
        CharacterChange::MoveSpeed(speed) => body.move_speed = *speed,
        CharacterChange::WarpFollowers => body.warp_followers_to_leader(),
        CharacterChange::PartySynchro(on) => body.synchro = *on,
        CharacterChange::PartyFollowing(on) => body.following = *on,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{ROUTE_REPEAT, ROUTE_SKIP, ROUTE_WAIT};
    use crate::collision::MapCollision;
    use crate::common_event::CommonEvents;
    use crate::key_input::BasicKeyRead;
    use crate::parallel::NO_MAP_EVENT;
    use crate::player::DEFAULT_WALK_TICKS;
    use crate::screen::SCROLL_INSTANT;
    use crate::test_support::{
        at, command, map, message, move_route, test_common_event, test_event, tileset,
        triggered_common_event,
    };
    use pretty_assertions::assert_eq;
    use wolf_parsers::tileset::passability::{self, ALL_BLOCKED};
    use wolf_parsers::{EventCommand, WolfMap, WolfString, WolfTileSet};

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

    /// Presses confirm: the hero's input half (after the main event) marks
    /// the action-key events, and the first one marked starts on the next
    /// tick, whose signal this returns.
    /// Ticks without keys (at least once) until the open message's
    /// typewriter has shown it all.
    fn type_out(
        runner: &mut EventRunner,
        player: &mut Player,
        events: &[WolfMapEvent],
        world: &MapCollision<'_>,
    ) {
        for _ in 0..100 {
            runner.tick(player, &held(None, false), events, world);
            if runner.shown_message().is_none_or(ShownMessage::is_complete) {
                return;
            }
        }
        panic!("the message does not finish typing");
    }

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
        let events = [visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("Hi"), message("Bye")],
        ))];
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
        // Release, press: the window closes after the hero's input,
        // and the event goes on at the next tick.
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(
            runner.tick(&mut player, &held(None, true), &events, &world),
            None
        );
        assert_eq!(runner.message(), None, "closed");
        assert_eq!(
            runner.tick(&mut player, &held(None, false), &events, &world),
            shown("Bye")
        );
        // Closing the last message: the press is still down when the event
        // ends on the next tick, but it is not a new press.
        runner.tick(&mut player, &held(None, true), &events, &world);
        let done = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(done, Some(InterpreterSignal::Completed));
        assert!(!runner.is_busy());
        for _ in 0..3 {
            let held_down = runner.tick(&mut player, &held(None, true), &events, &world);
            assert_eq!(held_down, None, "the closing press does not restart it");
        }
        assert!(!runner.is_busy());
    }

    #[test]
    fn action_key_needs_an_event_and_a_resting_player() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            4,
            6,
            TRIGGER_ACTION_KEY,
            vec![message("Hi")],
        ))];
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
    fn command_126_stops_the_heros_directions_and_action_key() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("Hi")],
        ))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        // CE 39 line 53 `[496]`: directions off for movement, so no step
        // and no turn.
        assert!(runner.world.key_permissions.apply(496));
        for _ in 0..3 {
            runner.tick(
                &mut player,
                &held(Some(Direction::Left), false),
                &events,
                &world,
            );
        }
        assert_eq!(
            (player.tile_x, player.is_moving, player.facing),
            (4, false, Direction::Down)
        );
        // Confirm off for movement: the action key marks nothing.
        assert!(runner.world.key_permissions.apply(0x101));
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        assert!(!runner.is_busy());
        // `[240]` and confirm back on: the hero walks and talks again.
        runner.world.key_permissions.apply(0xF1);
        runner.tick(
            &mut player,
            &held(Some(Direction::Left), false),
            &events,
            &world,
        );
        assert!(player.is_moving);
        for _ in 0..DEFAULT_WALK_TICKS {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        player.warp(4, 4);
        player.facing = Direction::Down;
        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
    }

    /// The direction of the step `player` started, if any.
    fn step_of(player: &Player) -> Option<Direction> {
        player
            .is_moving
            .then(|| {
                Direction::from_delta(
                    player.target_x - player.tile_x,
                    player.target_y - player.tile_y,
                )
            })
            .flatten()
    }

    #[test]
    fn the_hero_walks_by_the_settled_code() {
        // settings byte 2 picks the 8-dir or the 4-dir
        // code, settled from the keys, not the keys netted out.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let keys = |held: &str| InputSnapshot {
            up: held.contains('U'),
            down: held.contains('D'),
            left: held.contains('L'),
            right: held.contains('R'),
            ..InputSnapshot::default()
        };
        use Direction::{Down, Left, UpLeft};
        for (directions, held, step) in [
            // Up and down pressed together: down, the later key.
            (8, "UD", Some(Down)),
            (4, "UD", Some(Down)),
            (8, "UL", Some(UpLeft)),
            // 4-Dir from rest: the horizontal key.
            (4, "UL", Some(Left)),
            // Neither 8 nor 4: the hero does not walk.
            (0, "UL", None),
            (2, "D", None),
        ] {
            let mut runner = EventRunner::new();
            runner.character_settings.directions = directions;
            let mut player = Player::new(4, 4);
            runner.tick(&mut player, &keys(held), &[], &world);
            assert_eq!(step_of(&player), step, "{directions} {held}");
        }
        // 4-Dir: up held on, then left pressed: left takes over (no
        // continuity lock).
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        hold_for(&mut runner, &mut player, keys("U"), &[], &world, 1);
        assert_eq!(step_of(&player), Some(Direction::Up));
        let ticks = DEFAULT_WALK_TICKS - 1;
        hold_for(&mut runner, &mut player, keys("U"), &[], &world, ticks);
        // The step arrives on this tick, and the next starts from (4, 3).
        runner.tick(&mut player, &keys("UL"), &[], &world);
        assert_eq!((player.tile_x, player.tile_y), (4, 3));
        assert_eq!(step_of(&player), Some(Direction::Left));
    }

    #[test]
    fn the_hero_walks_the_enabled_half_of_a_diagonal() {
        // a diagonal with one half disabled for
        // movement (command 126) walks the other; a cardinal disabled does
        // nothing, even while the opposite key is held.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let up_left = InputSnapshot {
            up: true,
            left: true,
            ..InputSnapshot::default()
        };
        let left_right = InputSnapshot {
            left: true,
            right: true,
            ..InputSnapshot::default()
        };
        let runner = |disabled: i32| {
            let mut runner = EventRunner::new();
            runner.character_settings.directions = 8;
            runner.world.key_permissions.apply(disabled);
            runner
        };
        // Up off (`[0x180]`): up-left walks left.
        let mut up_off = runner(0x180);
        let mut player = Player::new(4, 4);
        up_off.tick(&mut player, &up_left, &[], &world);
        assert_eq!(
            (step_of(&player), player.facing),
            (Some(Direction::Left), Direction::Left)
        );
        // Left off: up.
        let mut left_off = runner(0x120);
        let mut player = Player::new(4, 4);
        left_off.tick(&mut player, &up_left, &[], &world);
        assert_eq!(step_of(&player), Some(Direction::Up));
        // Both off: nothing.
        let mut both_off = runner(0x1A0);
        let mut player = Player::new(4, 4);
        both_off.tick(&mut player, &up_left, &[], &world);
        assert_eq!((step_of(&player), player.facing), (None, Direction::Down));
        // Right off, left and right pressed together: the code is right,
        // which is off, so the hero neither steps nor turns, though left
        // is held.
        let mut right_off = runner(0x140);
        let mut player = Player::new(4, 4);
        right_off.tick(&mut player, &left_right, &[], &world);
        assert_eq!((step_of(&player), player.facing), (None, Direction::Down));
    }

    #[test]
    fn key_waits_repeat_by_system_variables_15_and_16() {
        // An autorun 4-Dir key wait (`123 [V0, 0x81]`) over and over, down
        // held from the first tick: the press answers, then the repeat at
        // the first wait (system variable 15) and every next wait (16)
        // after it.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(
            0,
            1,
            1,
            TRIGGER_AUTORUN,
            vec![command(123, &[2_000_000, 0x81])],
        )];
        let answers = |runner: &mut EventRunner| -> Vec<usize> {
            let mut player = Player::new(4, 4);
            // The autorun event starts in its wait; down is pressed next.
            runner.tick(&mut player, &held(None, false), &events, &world);
            assert!(runner.is_busy());
            let down = held(Some(Direction::Down), false);
            (1..=24)
                .filter(|_| {
                    runner.tick(&mut player, &down, &events, &world);
                    let answered = v(runner, 0) != 0;
                    runner
                        .world
                        .variables
                        .set_int(trigger_scope(1), 2_000_000, 0);
                    answered
                })
                .collect()
        };
        let mut runner = runner_with(&[]);
        let scope = trigger_scope(1);
        runner.world.variables.set_int(scope, 9_000_015, 3);
        runner.world.variables.set_int(scope, 9_000_016, 2);
        assert_eq!(
            answers(&mut runner),
            [1, 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24]
        );
        // Game.exe's defaults, 16 and 5.
        assert_eq!(answers(&mut runner_with(&[])), [1, 17, 22]);
    }

    #[test]
    fn character_changes_apply_to_the_hero_and_map_events() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(3, 2, 2, TRIGGER_ACTION_KEY, Vec::new()))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        let changes = [
            (
                RouteTarget::Hero,
                CharacterChange::PixelMove { x: 11, y: -2 },
            ),
            (RouteTarget::Hero, CharacterChange::WalkingPose(true)),
            (RouteTarget::Hero, CharacterChange::MoveSpeed(5)),
            (
                RouteTarget::Event(3),
                CharacterChange::Facing(Direction::Left),
            ),
            (RouteTarget::Event(3), CharacterChange::MoveSpeed(5)),
            (
                RouteTarget::Event(3),
                CharacterChange::Option {
                    option: page_options::FIXED_DIRECTION,
                    on: true,
                },
            ),
            // Not on the map: nothing.
            (RouteTarget::Event(9), CharacterChange::MoveSpeed(1)),
        ];
        runner
            .world
            .character_changes
            .extend(changes.map(|(target, change)| {
                crate::character_effect::CharacterChangeRequest { target, change }
            }));
        runner.tick(&mut player, &held(None, false), &events, &world);
        // 11 pixels right: one half tile (8) and 3 pixels; 2 up: half a
        // tile up with 6 pixels.
        assert_eq!(player.position(), HalfPoint { x: 9, y: 7 });
        assert_eq!(player.pixel, (3, 6));
        assert!(player.walking_pose);
        assert_eq!(player.move_speed, 5, "route command 29 reaches the hero");
        assert_eq!(player.step_ticks(), 2);
        let actor = &runner.actors[0];
        assert_eq!((actor.body.facing, actor.move_speed), (Direction::Left, 5));
        assert!(actor.has_option(page_options::FIXED_DIRECTION));
        assert!(runner.world.character_changes.is_empty());
    }

    #[test]
    fn marked_events_start_in_map_order_one_after_another() {
        // Game.exe marks every action-key event on the hero's tile and the
        // first on the faced tile, then starts
        // the first marked by map index; the others keep their marks and
        // start in turn, each as soon as the one before
        // ends, in the same tick.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(
                0,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![message("front")],
            )),
            test_event(1, 4, 4, TRIGGER_ACTION_KEY, vec![message("under")]),
            visible(test_event(
                2,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![message("behind")],
            )),
        ];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4); // faces down
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("front")
        );
        let release = held(None, false);
        runner.tick(&mut player, &release, &events, &world);
        runner.tick(&mut player, &held(None, true), &events, &world);
        // Event 0 ends, and event 1 (own tile, marked too) starts in the
        // same tick; event 2 (faced, but after event 0) was not marked.
        assert_eq!(
            runner.tick(&mut player, &release, &events, &world),
            shown("under")
        );
        assert_eq!(runner.interpreter.event_id(), Some(1));
        type_out(&mut runner, &mut player, &events, &world);
        runner.tick(&mut player, &held(None, true), &events, &world);
        let done = runner.tick(&mut player, &release, &events, &world);
        assert_eq!(done, Some(InterpreterSignal::Completed));
        assert_eq!(runner.tick(&mut player, &release, &events, &world), None);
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

    #[test]
    fn no_clip_lets_the_hero_walk_through_walls() {
        // The wall at (6, 2) stops the hero at (5, 2); with no-clip it
        // walks through it, as far as the map's last column.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let right = held(Some(Direction::Right), false);
        let mut runner = EventRunner::new();
        let mut player = Player::new(5, 2);
        assert_eq!(
            hold_for(&mut runner, &mut player, right, &[], &world, 30),
            (5, 2)
        );
        runner.world.no_clip = true;
        assert_eq!(
            hold_for(&mut runner, &mut player, right, &[], &world, 60).0,
            8
        );
        // The map's edge still holds the hero.
        let mut runner = EventRunner::new();
        runner.world.no_clip = true;
        let mut player = Player::new(8, 2);
        let x = hold_for(&mut runner, &mut player, right, &[], &world, 60).0;
        assert_eq!(x, 8, "the map is 9 tiles wide");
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
    fn stationary_events_tick_without_building_the_obstacle_tables() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events: Vec<WolfMapEvent> = (0..150)
            .map(|id| {
                visible(test_event(
                    id,
                    i32::try_from(id % 9).unwrap(),
                    5,
                    0,
                    Vec::new(),
                ))
            })
            .collect();
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        // The hero's own step builds its tables; the 150 events' must not.
        runner.scratch = TickScratch::default();
        for _ in 0..10 {
            runner.update_map_events(&player, &events, &world, ControlInput::default());
        }
        assert_eq!(runner.scratch.occupants.capacity(), 0);
        assert_eq!(runner.scratch.tiles.capacity(), 0);
        assert_eq!(runner.scratch.entities.capacity(), 0);
    }

    #[test]
    fn indexed_lookups_agree_with_the_search_by_id() {
        let events = [
            visible(test_event(7, 1, 1, 0, Vec::new())),
            visible(test_event(3, 2, 2, 0, Vec::new())),
        ];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        for (index, event) in events.iter().enumerate() {
            assert_eq!(
                runner.shown_page_index_at(index, event),
                runner.shown_page_index(event)
            );
            assert_eq!(
                runner.active_page_at(index, event),
                runner.active_page(event)
            );
        }
        // A wrong index falls back to the search by ID.
        assert_eq!(
            runner.active_page_at(1, &events[0]),
            runner.active_page(&events[0])
        );
        assert_eq!(
            runner.active_page_at(9, &events[0]),
            runner.active_page(&events[0])
        );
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
        runner.character_settings.directions = 8;
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &up_right, &events, &world);
        assert_eq!((player.target_x, player.target_y), (4, 3));
        assert_eq!(player.facing, Direction::UpRight);
        // Walking by the 4-dir code, the same keys from rest give
        // right, the later key: blocked, the hero turns in place.
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &up_right, &events, &world);
        assert!(!player.is_moving);
        assert_eq!(player.facing, Direction::Right);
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

    /// The hero's forced route of `ids` (route commands), "Skip" when blocked.
    fn hero_route(ids: &[u8]) -> wolf_parsers::MovementRoute {
        wolf_parsers::MovementRoute {
            unknown: [3, 3, 3, 0, 3],
            flags: ROUTE_SKIP,
            commands: ids
                .iter()
                .map(|&id| wolf_parsers::RouteCommand {
                    id,
                    args: Vec::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_refused_hero_route_step_bumps_only_when_the_host_asks() {
        // The hero's route steps up into the NPC's tile. The route marks nothing by itself (the
        // key path does); the host's bump entry marks the touch event the refused step ran into.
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
        runner.hero.force_route(hero_route(&[3]));
        let idle = held(None, false);
        for _ in 0..4 {
            runner.tick(&mut player, &idle, &events, &world);
        }
        assert_eq!(
            (player.tile_x, player.tile_y),
            (4, 4),
            "the step is refused"
        );
        assert_eq!(
            runner.find_marked_event(&events),
            None,
            "the route marks nothing"
        );
        assert!(runner.bump_refused_hero_step(&events, &world));
        assert_eq!(runner.find_marked_event(&events), Some(0));
        assert!(
            !runner.bump_refused_hero_step(&events, &world),
            "the refused step is read once"
        );
    }

    #[test]
    fn a_hero_route_step_that_took_bumps_nothing() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            4,
            1,
            TRIGGER_PLAYER_TOUCH,
            vec![message("Hey!")],
        ))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        runner.hero.force_route(hero_route(&[3]));
        let idle = held(None, false);
        for _ in 0..4 {
            runner.tick(&mut player, &idle, &events, &world);
        }
        assert!(!runner.bump_refused_hero_step(&events, &world));
        assert_eq!(runner.find_marked_event(&events), None);
    }

    #[test]
    fn the_bump_entry_marks_nothing_while_an_event_runs() {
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
        runner.hero.force_route(hero_route(&[3]));
        let idle = held(None, false);
        for _ in 0..4 {
            runner.tick(&mut player, &idle, &events, &world);
        }
        let scope = EventScope {
            map_id: 0,
            event_id: NO_MAP_EVENT,
        };
        runner.interpreter.start(scope, &[message("Busy")]);
        assert!(!runner.bump_refused_hero_step(&events, &world));
        assert_eq!(runner.find_marked_event(&events), None);
    }

    #[test]
    fn action_key_passes_over_floor_events_in_front() {
        // A graphic-less event on an open tile is "on the floor":
        // only standing on it reaches it. The same event on
        // a wall is reached from in front.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            test_event(0, 4, 5, TRIGGER_ACTION_KEY, vec![message("floor")]),
            test_event(1, 6, 2, TRIGGER_ACTION_KEY, vec![message("wall")]),
        ];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4); // faces down, at event 0
        let press = held(None, true);
        assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
        assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
        assert!(!runner.is_busy());
        let mut runner = EventRunner::new();
        let mut player = Player::new(5, 2);
        player.facing = Direction::Right;
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("wall")
        );
    }

    #[test]
    fn action_key_reaches_past_counters_but_not_walls() {
        // A shop counter at (4, 3) and a plain wall at (6, 3), each with a
        // clerk behind it.
        const COUNTER: u32 = 2;
        let mut tiles = vec![0; 81];
        tiles[3 * 9 + 4] = COUNTER;
        tiles[3 * 9 + 6] = 1;
        let map = map(9, 9, &[&tiles]);
        let tileset = tileset(&[
            (1, ALL_BLOCKED),
            (COUNTER, ALL_BLOCKED | passability::COUNTER),
        ]);
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(
                0,
                4,
                2,
                TRIGGER_ACTION_KEY,
                vec![message("Welcome!")],
            )),
            visible(test_event(
                1,
                6,
                2,
                TRIGGER_ACTION_KEY,
                vec![message("Psst")],
            )),
        ];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        player.facing = Direction::Up;
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("Welcome!")
        );

        let mut runner = EventRunner::new();
        let mut player = Player::new(6, 4);
        player.facing = Direction::Up;
        let press = held(None, true);
        assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
        assert_eq!(runner.tick(&mut player, &press, &events, &world), None);
        assert!(!runner.is_busy(), "a wall is no counter");
    }

    #[test]
    fn action_targets_list_the_events_the_press_would_mark_without_marking() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(
                0,
                4,
                4,
                TRIGGER_ACTION_KEY,
                vec![message("here")],
            )),
            visible(test_event(
                1,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![message("ahead")],
            )),
            visible(test_event(
                2,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![message("second")],
            )),
            visible(test_event(
                3,
                5,
                4,
                TRIGGER_PLAYER_TOUCH,
                vec![message("touch")],
            )),
        ];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        // At the hero first, then the first one in front, in map order.
        assert_eq!(runner.action_targets(&events, &world, &player), vec![0, 1]);
        assert_eq!(runner.find_marked_event(&events), None, "read-only");
        // Facing away: only the one the hero stands on.
        player.facing = Direction::Left;
        assert_eq!(runner.action_targets(&events, &world, &player), vec![0]);
    }

    #[test]
    fn action_targets_pass_over_events_on_the_floor() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            test_event(0, 4, 5, TRIGGER_ACTION_KEY, vec![message("floor")]),
            test_event(1, 6, 2, TRIGGER_ACTION_KEY, vec![message("wall")]),
        ];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let player = Player::new(4, 4);
        assert_eq!(runner.action_targets(&events, &world, &player), vec![]);
        let mut player = Player::new(5, 2);
        player.facing = Direction::Right;
        assert_eq!(runner.action_targets(&events, &world, &player), vec![1]);
    }

    #[test]
    fn action_targets_reach_past_a_counter_but_not_a_wall() {
        const COUNTER: u32 = 2;
        let mut tiles = vec![0; 81];
        tiles[3 * 9 + 4] = COUNTER;
        tiles[3 * 9 + 6] = 1;
        let map = map(9, 9, &[&tiles]);
        let tileset = tileset(&[
            (1, ALL_BLOCKED),
            (COUNTER, ALL_BLOCKED | passability::COUNTER),
        ]);
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(
                0,
                4,
                2,
                TRIGGER_ACTION_KEY,
                vec![message("Welcome!")],
            )),
            visible(test_event(
                1,
                6,
                2,
                TRIGGER_ACTION_KEY,
                vec![message("Psst")],
            )),
        ];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        player.facing = Direction::Up;
        assert_eq!(runner.action_targets(&events, &world, &player), vec![0]);
        let mut player = Player::new(6, 4);
        player.facing = Direction::Up;
        assert_eq!(runner.action_targets(&events, &world, &player), vec![]);
    }

    #[test]
    fn action_targets_are_what_the_action_key_marks() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("Hi")],
        ))];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        assert_eq!(runner.action_targets(&events, &world, &player), vec![0]);
        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
    }

    #[test]
    fn event_tiles_are_the_cells_the_path_search_holds_for_the_event() {
        let mut events = [
            visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, Vec::new())),
            visible(test_event(1, 6, 5, TRIGGER_ACTION_KEY, Vec::new())),
            visible(test_event(2, 8, 5, TRIGGER_ACTION_KEY, Vec::new())),
        ];
        events[0].pages[0].flags = 0;
        events[1].pages[0].flags = page_options::HALF_TILE_UP;
        events[2].pages[0].flags =
            page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT | page_options::HITBOX_1X1;
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let tiles = |index| {
            let mut tiles = runner.event_tiles(&events, index);
            tiles.sort_unstable();
            tiles
        };
        assert_eq!(tiles(0), vec![(4, 5)]);
        // Half a tile up with the standard hitbox: the row below its position.
        assert_eq!(tiles(1), vec![(6, 5)]);
        // Half a tile up and left with the 1x1 hitbox: two columns, two rows.
        assert_eq!(tiles(2), vec![(7, 4), (7, 5), (8, 4), (8, 5)]);
        assert_eq!(tiles(3), vec![], "no such event");
    }

    #[test]
    fn hero_walk_length_is_the_plan_auto_move_would_follow() {
        // A wall across row 3 with a gap at x = 8: the way to (4, 2) goes
        // round it. Tile (0, 6) is walled in.
        let mut tiles = vec![0; 81];
        for x in 0..8 {
            tiles[3 * 9 + x] = 1;
        }
        for (x, y) in [(1, 6), (0, 5), (0, 7)] {
            tiles[y * 9 + x] = 1;
        }
        let map = map(9, 9, &[&tiles]);
        let tileset = tileset(&[(1, ALL_BLOCKED)]);
        let world = MapCollision::new(&map, &tileset);
        let runner = EventRunner::new();
        let player = Player::new(4, 4);
        let near = runner.hero_walk_length(&[], &world, &player, (4, 6));
        let far = runner.hero_walk_length(&[], &world, &player, (4, 2));
        assert!(near.is_some_and(|near| far.is_some_and(|far| far > near + 4)));
        assert_eq!(runner.hero_walk_length(&[], &world, &player, (0, 6)), None);
    }

    #[test]
    fn half_tile_movement_steps_half_tiles_in_half_the_move_speed_ticks() {
        // With "0.5 Tile" movement a step moves one unit, and takes half a
        // tile step's ticks: the drawn speed is the same.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        runner.step_unit = StepUnit::Half;
        runner.hero_full_hitbox = true;
        let mut player = Player::new(2, 2);
        let right = held(Some(Direction::Right), false);
        runner.tick(&mut player, &right, &[], &world);
        assert_eq!(player.target_position(), HalfPoint { x: 5, y: 4 });
        assert_eq!(player.step_duration, DEFAULT_WALK_TICKS / 2);
        let idle = held(None, false);
        for _ in 0..DEFAULT_WALK_TICKS / 2 {
            runner.tick(&mut player, &idle, &[], &world);
        }
        assert!(!player.is_moving);
        assert_eq!(player.position(), HalfPoint { x: 5, y: 4 });
        assert_eq!((player.tile_x, player.half), (2, (1, 0)));
        // Drawn half a tile right of tile 2.
        assert_eq!(player.render_position(16.0), (40.0, 32.0));
        // The wall at (6, 2): the feet reach x = 10 at the most (columns
        // 10, 11 on tile 5), then the next half step is refused.
        let steps = hold_for(&mut runner, &mut player, right, &[], &world, 60);
        assert_eq!(steps, (5, 2));
        assert_eq!(player.position(), HalfPoint { x: 10, y: 4 });
        // Whole-tile movement is unchanged.
        let mut whole = EventRunner::new();
        let mut player = Player::new(2, 2);
        whole.tick(&mut player, &right, &[], &world);
        assert_eq!(player.target_position(), HalfPoint { x: 6, y: 4 });
        assert_eq!(player.step_duration, DEFAULT_WALK_TICKS);
    }

    #[test]
    fn half_tile_action_key_reads_six_counter_positions() {
        // A desk at (4, 3) and a clerk at (5, 2). From tile (5, 4)
        // facing up, the faced position (10, 6) is over tile (5, 3), not
        // the desk; Game.exe's six-point test (settings byte
        // 8 = 0) also reads x − 1, on the desk, and reaches past it.
        const DESK: u32 = 2;
        let mut tiles = vec![0; 81];
        tiles[3 * 9 + 4] = DESK;
        let map = map(9, 9, &[&tiles]);
        let tileset = tileset(&[(DESK, ALL_BLOCKED | passability::COUNTER)]);
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            5,
            2,
            TRIGGER_ACTION_KEY,
            vec![message("Welcome!")],
        ))];
        let mut whole = EventRunner::new();
        whole.hero_full_hitbox = true;
        let mut player = Player::new(5, 4);
        player.facing = Direction::Up;
        let press = held(None, true);
        whole.tick(&mut player, &press, &events, &world);
        whole.tick(&mut player, &press, &events, &world);
        assert!(!whole.is_busy(), "whole tiles: no counter in front");
        let mut half = EventRunner::new();
        half.step_unit = StepUnit::Half;
        half.hero_full_hitbox = true;
        let mut player = Player::new(5, 4);
        player.facing = Direction::Up;
        assert_eq!(
            talk(&mut half, &mut player, &events, &world),
            shown("Welcome!")
        );
    }

    #[test]
    fn event_touch_starts_when_an_npc_walks_into_the_player() {
        // The NPC steps down twice; the second step runs into the player,
        // which marks it.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let npc = test_event(0, 2, 1, TRIGGER_EVENT_TOUCH, vec![message("Gotcha!")]);
        let events = [routed(npc, &[0, 0], 0)];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(2, 3);
        let idle = held(None, false);
        let mut shown_at = None;
        for tick in 1..=30 {
            if runner.tick(&mut player, &idle, &events, &world) == shown("Gotcha!") {
                shown_at = Some(tick);
                break;
            }
        }
        assert!(shown_at.is_some(), "the NPC's touch starts it");
        assert_eq!(runner.event_position(0, &events[0]), (2, 2));
        assert_eq!((player.tile_x, player.tile_y), (2, 3));
    }

    #[test]
    fn event_touch_starts_when_bumped_or_stood_on() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let up = held(Some(Direction::Up), false);
        // A solid NPC: walking into it marks it.
        let events = [visible(test_event(
            0,
            4,
            3,
            TRIGGER_EVENT_TOUCH,
            vec![message("Oof")],
        ))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        assert_eq!(runner.tick(&mut player, &up, &events, &world), None);
        assert_eq!(runner.tick(&mut player, &up, &events, &world), shown("Oof"));

        // A floor event: the hero standing on it marks it every frame,
        // so it starts again each time it ends.
        let events = [test_event(0, 4, 3, TRIGGER_EVENT_TOUCH, Vec::new())];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let idle = held(None, false);
        let mut starts = 0;
        for tick in 0..DEFAULT_WALK_TICKS + 6 {
            let input = if tick == 0 { &up } else { &idle };
            if runner.tick(&mut player, input, &events, &world)
                == Some(InterpreterSignal::Completed)
            {
                starts += 1;
            }
        }
        assert_eq!(
            (player.tile_x, player.tile_y, player.is_moving),
            (4, 3, false)
        );
        assert_eq!(starts, 6, "once per tick while stood on");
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
    fn npcs_stand_still_while_a_main_event_runs_unless_230_lets_them_move() {
        // A walker at (1, 6) steps right forever; the player talks to the
        // event at (3, 3) from below.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let walker = routed(
            test_event(1, 1, 6, 0, Vec::new()),
            &[2],
            crate::actor::ROUTE_REPEAT,
        );
        let idle = held(None, false);
        let walked = |talker: Vec<wolf_parsers::EventCommand>| {
            let events = [visible(test_event(0, 3, 3, 0, talker)), walker.clone()];
            let mut runner = EventRunner::new();
            runner.reset_actors(&events);
            let mut player = Player::new(3, 4);
            player.facing = Direction::Up;
            let press = held(None, true);
            runner.tick(&mut player, &press, &events, &world);
            runner.tick(&mut player, &press, &events, &world);
            // A step under way finishes; then the page's route may wait.
            hold_for(&mut runner, &mut player, idle, &events, &world, 9);
            let before = runner.event_position(1, &events[1]);
            hold_for(&mut runner, &mut player, idle, &events, &world, 24);
            assert!(runner.interpreter.is_running(), "the message is up");
            runner.event_position(1, &events[1]).0 - before.0
        };
        assert_eq!(walked(vec![message("Hi")]), 0);
        let allow = crate::test_support::command(crate::interpreter::OPCODE_EVENTS_MOVE_ON, &[]);
        // 9 frames a tile: the step's 8, and the frame the repeating route
        // spends at its end.
        assert_eq!(walked(vec![allow, message("Hi")]), 2);
    }

    #[test]
    fn opacity_changes_apply_to_the_hero() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        assert_eq!(runner.hero.opacity, 255);
        for opacity in [0, 255] {
            runner
                .world
                .character_changes
                .push(crate::character_effect::CharacterChangeRequest {
                    target: RouteTarget::Hero,
                    change: CharacterChange::Opacity(opacity),
                });
            runner.tick(&mut player, &held(None, false), &[], &world);
            assert_eq!(runner.hero.opacity, opacity);
        }
    }

    #[test]
    fn a_character_graphic_change_sets_the_party_leader_or_the_events_sheet() {
        // Command 290 type 50: the hero's sheet is the party leader's, a
        // map event's is its route sprite; the no-op type changes nothing.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(3, 4, 5, TRIGGER_AUTORUN, Vec::new())];
        let mut runner = EventRunner::new();
        runner.world.party.insert(1, "CharaChip/Old.png");
        runner.world.party.insert(2, "CharaChip/Second.png");
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        let request =
            |target, change| crate::character_effect::CharacterChangeRequest { target, change };
        runner.world.character_changes.extend([
            request(
                RouteTarget::Hero,
                CharacterChange::Graphic("Mask".to_owned()),
            ),
            request(
                RouteTarget::Event(3),
                CharacterChange::Graphic("Npc".to_owned()),
            ),
            request(RouteTarget::Hero, CharacterChange::NoOp),
            request(RouteTarget::Event(3), CharacterChange::NoOp),
        ]);
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(runner.world.party.leader(), "Mask");
        assert_eq!(runner.world.party.sprite(1), "CharaChip/Second.png");
        assert_eq!(runner.actors[0].sprite.as_deref(), Some("Npc"));
    }

    #[test]
    fn a_hero_set_graphic_route_command_sets_the_party_leader() {
        // Route command 44 on the hero and party slot 0 are one field in
        // Game.exe: row 1 of "Character Sprites".
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let commands = vec![
            move_route(-2, ROUTE_SKIP | ROUTE_WAIT, &[(44, &[1])]),
            message("done"),
        ];
        let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
        let mut runner = EventRunner::new();
        runner.world.databases.system = Some(crate::test_support::test_system_database());
        runner.world.party.insert(1, "CharaChip/Old.png");
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        let right = held(Some(Direction::Right), false);
        for _ in 0..20 {
            if runner.tick(&mut player, &right, &events, &world) == shown("done") {
                break;
            }
        }
        assert_eq!(runner.world.party.leader(), "CharaChip/Mask.png");
        // The route's graphic is not forced on later changes of the party.
        runner.world.party.set(1, "CharaChip/Hero.png");
        runner.tick(&mut player, &right, &events, &world);
        assert_eq!(runner.world.party.leader(), "CharaChip/Hero.png");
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
        let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        // Tick 2 starts the event, whose 201 hands the hero its route; the
        // hero follows it in its movement half, from tick 3 on.
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        // The 201's setter runs the first pass at once: the step
        // is under way when the tick ends.
        assert!(player.is_moving);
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
        // The step began in tick 2's 201 and ends on tick 10
        // before the main event, which runs the event's 201 and its message
        // that tick.
        assert_eq!(shown_at, Some(10));
        assert_eq!((player.tile_x, player.tile_y), (3, 4));
        assert_eq!(runner.world.routes_running, [RouteTarget::Event(3)]);
        // Arrived after its 8-tick step from tick 12; the route ends once
        // the pause of the page's move frequency (16 ticks) after its
        // command is over.
        for _ in 0..9 {
            runner.tick(&mut player, &right, &events, &world);
        }
        assert_eq!(runner.event_position(0, &events[0]), (5, 5));
        for _ in 0..16 {
            runner.tick(&mut player, &right, &events, &world);
        }
        assert_eq!(runner.world.routes_running, []);
    }

    #[test]
    fn a_follower_route_walks_the_follower_and_can_be_waited_for() {
        // Command 201 on `-4`, follower 1: the event waits for the
        // route, the follower steps right off the stack, the hero stays.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let commands = vec![
            move_route(-4, ROUTE_SKIP | ROUTE_WAIT, &[(2, &[])]),
            message("done"),
        ];
        let events = [visible(test_event(3, 1, 3, TRIGGER_ACTION_KEY, commands))];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(1, 2);
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        assert_eq!(runner.world.routes_running, [RouteTarget::Follower(1)]);
        assert!(player.followers[1].is_moving);
        let mut shown_at = None;
        for tick in 3..=30 {
            if runner.tick(&mut player, &held(None, false), &events, &world) == shown("done") {
                shown_at = Some(tick);
                break;
            }
        }
        assert!(shown_at.is_some(), "the wait ended");
        assert!(runner.world.routes_running.is_empty());
        assert_eq!((player.tile_x, player.tile_y), (1, 2));
        assert_eq!(
            player
                .followers
                .iter()
                .map(|f| (f.tile_x, f.tile_y))
                .collect::<Vec<_>>(),
            [(1, 2), (2, 2), (1, 2), (1, 2), (1, 2)]
        );
        assert!(player.followers.iter().all(|f| !f.routed), "released");
    }

    #[test]
    fn follower_actors_are_readable_by_slot() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(1, 2);
        assert_eq!(runner.follower_actor(0).map(|a| a.opacity), Some(255));
        assert!(runner.follower_actor(FOLLOWER_COUNT).is_none());
        runner
            .world
            .character_changes
            .push(crate::CharacterChangeRequest {
                target: RouteTarget::Follower(1),
                change: CharacterChange::Opacity(40),
            });
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert_eq!(runner.follower_actor(1).map(|a| a.opacity), Some(40));
        assert_eq!(runner.follower_actor(0).map(|a| a.opacity), Some(255));
    }

    #[test]
    fn a_follower_route_with_command_44_sets_follower_sprite() {
        // Route command 44 on a follower (target -3) picks row 1 of
        // "Character Sprites" for that follower alone.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let commands = vec![
            move_route(-3, ROUTE_SKIP | ROUTE_WAIT, &[(44, &[1])]),
            message("done"),
        ];
        let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands))];
        let mut runner = EventRunner::new();
        runner.world.databases.system = Some(crate::test_support::test_system_database());
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        assert_eq!(
            runner.follower_actor(0).and_then(|a| a.sprite.as_deref()),
            None
        );
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        let right = held(Some(Direction::Right), false);
        for _ in 0..20 {
            if runner.tick(&mut player, &right, &events, &world) == shown("done") {
                break;
            }
        }
        assert_eq!(
            runner.follower_actor(0).and_then(|a| a.sprite.as_deref()),
            Some("CharaChip/Mask.png")
        );
        assert_eq!(
            runner.follower_actor(1).and_then(|a| a.sprite.as_deref()),
            None
        );
    }

    #[test]
    fn a_hero_step_does_not_lead_a_follower_under_a_route() {
        // A repeating route that only waits keeps follower 0 under route
        // while the hero walks away; the others still trail the hero.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(
            2,
            0,
            0,
            TRIGGER_PARALLEL,
            vec![move_route(-3, ROUTE_REPEAT, &[(29, &[3])])],
        )];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(1, 4);
        let right = held(Some(Direction::Right), false);
        for _ in 0..40 {
            runner.tick(&mut player, &right, &events, &world);
        }
        assert!(player.tile_x >= 4, "the hero walked");
        assert_eq!(runner.world.routes_running, [RouteTarget::Follower(0)]);
        assert_eq!(
            (player.followers[0].tile_x, player.followers[0].tile_y),
            (1, 4)
        );
        assert!(player.followers[1].tile_x > 1, "the others trail");
    }

    #[test]
    fn party_synchro_and_following_changes_reach_the_players_followers() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let change = |change| crate::character_effect::CharacterChangeRequest {
            target: RouteTarget::Hero,
            change,
        };
        runner.world.character_changes.extend([
            change(CharacterChange::PartySynchro(true)),
            change(CharacterChange::PartyFollowing(false)),
        ]);
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert!(player.synchro);
        assert!(!player.following);
        runner.world.character_changes.extend([
            change(CharacterChange::PartySynchro(false)),
            change(CharacterChange::PartyFollowing(true)),
        ]);
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert!(!player.synchro);
        assert!(player.following);
    }

    /// Next-only hero route of a command 201, CE 384's shape: speed, idle
    /// animation on, walk animation on.
    fn rearm(flags: u8) -> Vec<EventCommand> {
        vec![move_route(-2, flags, &[(29, &[3]), (32, &[]), (34, &[])])]
    }

    /// Holds right for `ticks` ticks under a parallel event running
    /// `commands` on the hero; the player's tile at the end.
    fn walk_under_parallel(commands: Vec<EventCommand>, ticks: usize) -> (i32, i32) {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(2, 0, 0, TRIGGER_PARALLEL, commands)];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(1, 4);
        let right = held(Some(Direction::Right), false);
        for _ in 0..ticks {
            runner.tick(&mut player, &right, &events, &world);
        }
        (player.tile_x, player.tile_y)
    }

    #[test]
    fn a_rearmed_next_only_route_never_blocks_the_hero() {
        // The UTF-8 3.x game's CE 384 re-arms such a route every frame; its first
        // pass runs inside the 201, so the input half never sees the flag
        let (x, y) = walk_under_parallel(rearm(ROUTE_SKIP), 40);
        assert_eq!((x >= 5, y), (true, 4), "the hero walked right");
    }

    #[test]
    fn a_rearmed_repeating_route_blocks_the_hero_for_ever() {
        assert_eq!(
            walk_under_parallel(rearm(ROUTE_SKIP | ROUTE_REPEAT), 40),
            (1, 4)
        );
    }

    #[test]
    fn a_route_with_a_step_blocks_the_hero_until_its_last_command() {
        let steps = vec![move_route(-2, ROUTE_SKIP, &[(29, &[3]), (1, &[])])];
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, steps))];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        talk(&mut runner, &mut player, &events, &world);
        assert_eq!(runner.world.routes_running, [RouteTarget::Hero]);
        let right = held(Some(Direction::Right), false);
        for _ in 0..40 {
            runner.tick(&mut player, &right, &events, &world);
            if runner.world.routes_running.is_empty() {
                break;
            }
            assert!(player.tile_x <= 4, "input moved the hero during the route");
        }
        assert!(runner.world.routes_running.is_empty());
        assert_eq!(player.tile_x, 3, "the route's step left, not the input");
    }

    #[test]
    fn a_route_pending_mid_step_ends_in_the_arrival_frames_move_half() {
        // A walk under way when the 201 comes: the runner's gate fails, the
        // flag is pending, and the arrival frame's move half runs the pass
        // before the input half (decision table row 5).
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(2, 0, 0, TRIGGER_PARALLEL, rearm(ROUTE_SKIP))];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(1, 4);
        let right = held(Some(Direction::Right), false);
        let mut pending = false;
        for _ in 0..40 {
            runner.tick(&mut player, &right, &events, &world);
            if player.is_moving {
                pending |= runner.hero.has_forced_route();
            } else {
                assert!(!runner.hero.has_forced_route(), "armed at rest");
            }
        }
        assert!(pending, "a route installed mid-step waits for the arrival");
    }

    #[test]
    fn forced_routes_step_events_that_show_no_page() {
        // The v2 game's bookshelf routes the gem, whose page waits
        // for the self variable the route itself sets. The route is the
        // character's own, so it runs with no page shown.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let commands = vec![move_route(8, ROUTE_SKIP, &[(2, &[])]), message("done")];
        let mut gem = visible(test_event(8, 6, 6, 0, Vec::new()));
        require(&mut gem, 0, 1_100_000, 1);
        let events = [
            visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, commands)),
            gem,
        ];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        talk(&mut runner, &mut player, &events, &world);
        assert!(runner.active_page(&events[1]).is_none());
        let idle = held(None, false);
        for _ in 0..40 {
            runner.tick(&mut player, &idle, &events, &world);
        }
        assert_eq!(runner.event_position(1, &events[1]), (7, 6));
        assert_eq!(runner.world.routes_running, []);
    }

    #[test]
    fn pageless_events_do_not_wander_without_a_forced_route() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut gem = routed(test_event(8, 6, 6, 0, Vec::new()), &[2], 0);
        require(&mut gem, 0, 1_100_000, 1);
        let events = [gem];
        let mut runner = EventRunner::new();
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        for _ in 0..60 {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        assert_eq!(runner.event_position(0, &events[0]), (6, 6));
    }

    #[test]
    fn the_mouse_position_is_shown_in_system_variables_71_and_72() {
        // CE 40 turns "Mouse X / Y" into the tile that was clicked.
        use crate::input::MouseState;
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let scope = trigger_scope(runner.map_id);
        let click = InputSnapshot {
            mouse: MouseState {
                x: 123,
                y: 45,
                left: true,
                ..MouseState::default()
            },
            ..InputSnapshot::default()
        };
        runner.tick(&mut player, &click, &[], &world);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_071), 123);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_072), 45);
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_071), 0);
    }

    #[test]
    fn the_wheel_of_each_tick_is_added_for_system_variable_76_to_take() {
        use crate::input::MouseState;
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let scope = trigger_scope(runner.map_id);
        let wheel = |notches| InputSnapshot {
            mouse: MouseState {
                wheel: notches,
                ..MouseState::default()
            },
            ..InputSnapshot::default()
        };
        runner.tick(&mut player, &wheel(2), &[], &world);
        runner.tick(&mut player, &wheel(-1), &[], &world);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_076), 1);
        runner.tick(&mut player, &wheel(0), &[], &world);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_076), 0, "taken");
    }

    #[test]
    fn the_hero_moving_variable_follows_the_hero() {
        // System variable 35, "Hero Moving? (1=YES)".
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let scope = trigger_scope(runner.map_id);
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 0);
        runner.tick(&mut player, &held(Some(Direction::Up), false), &[], &world);
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert!(player.is_moving);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 1);
        for _ in 0..DEFAULT_WALK_TICKS + 2 {
            runner.tick(&mut player, &held(None, false), &[], &world);
        }
        assert!(!player.is_moving);
        assert_eq!(runner.world.variables.get_int(scope, 9_000_035), 0);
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
    fn a_key_let_go_on_the_tick_after_an_arrival_stops_the_hero_on_that_tile() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let right = held(Some(Direction::Right), false);
        for _ in 0..=DEFAULT_WALK_TICKS {
            runner.tick(&mut player, &right, &[], &world);
        }
        // Arrived on (5, 4) and committed the next step, which has not run a tick.
        assert_eq!(
            (player.tile_x, player.target_x, player.is_moving),
            (5, 6, true)
        );
        assert!(player.is_unstarted_chained_step());
        assert!(player.followers[0].is_moving);

        // The key is up on the next tick: the step is taken back before it runs.
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert!(!player.is_moving);
        assert_eq!(
            (player.tile_x, player.target_x, player.step_progress),
            (5, 5, 0)
        );
        assert_eq!(player.animation_column(), crate::player::NEUTRAL_COLUMN);
        assert!(player.followers.iter().all(|follower| !follower.is_moving));
        for _ in 0..DEFAULT_WALK_TICKS {
            runner.tick(&mut player, &held(None, false), &[], &world);
        }
        assert_eq!(player.position(), HalfPoint::of_tile(5, 4));
    }

    #[test]
    fn a_held_key_or_a_tap_still_walks_whole_steps() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        // A key held on: the chain goes on past the arrival.
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let right = held(Some(Direction::Right), false);
        for _ in 0..=2 * DEFAULT_WALK_TICKS {
            runner.tick(&mut player, &right, &[], &world);
        }
        assert_eq!(
            (player.tile_x, player.target_x, player.is_moving),
            (6, 7, true)
        );
        // A tap of one tick from standstill walks its whole step after the key is up.
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &right, &[], &world);
        for _ in 0..=DEFAULT_WALK_TICKS {
            runner.tick(&mut player, &held(None, false), &[], &world);
        }
        assert_eq!(player.position(), HalfPoint::of_tile(5, 4));
        assert!(!player.is_moving);
    }

    #[test]
    fn a_step_chained_toward_a_direction_command_126_disables_is_taken_back() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let right = held(Some(Direction::Right), false);
        for _ in 0..=DEFAULT_WALK_TICKS {
            runner.tick(&mut player, &right, &[], &world);
        }
        assert!(player.is_unstarted_chained_step());
        // The key is still down, but the hero may no longer walk that way: nothing steers it.
        runner.world.key_permissions.movement.right = false;
        runner.tick(&mut player, &right, &[], &world);
        assert_eq!(
            (player.tile_x, player.is_moving, player.step_progress),
            (5, false, 0)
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
            x: 24,
            y: 48,
            flags: 16,
            direction: None,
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
        let events = [yuichi];
        assert!(runner.active_page(&events[0]).is_some());
        let scope = EventScope {
            map_id: 1,
            event_id: 0,
        };
        runner.world.variables.set_int(scope, 1_100_000, 1);
        assert!(runner.active_page(&events[0]).is_none());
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
        chest.pages[0].graphic_tile_id = 863;
        chest.pages[1].graphic_tile_id = 871;
        require(&mut chest, 1, 1_000_000, 1);
        let events = [chest];
        let mut runner = EventRunner::new();
        runner.map_id = 1;
        let mut player = Player::new(4, 4);
        assert_eq!(
            runner.active_page(&events[0]).map(|p| p.graphic_tile_id),
            Some(863)
        );
        let opened = talk(&mut runner, &mut player, &events, &world);
        assert_eq!(opened, shown("The chest contained the Dungeon Key!"));
        // The page switches as soon as the variable is set.
        assert_eq!(
            runner.active_page(&events[0]).map(|p| p.graphic_tile_id),
            Some(871)
        );
        type_out(&mut runner, &mut player, &events, &world);
        runner.tick(&mut player, &held(None, true), &events, &world);
        let done = runner.tick(&mut player, &held(None, false), &events, &world);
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
        let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, script))];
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
        // The choice window takes the press after the hero's input;
        // the picked case runs on the next tick.
        let pressed = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(pressed, None);
        assert_eq!(runner.interpreter.choices(), None);
        let picked = runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(picked, shown("No!"));
    }

    #[test]
    fn held_choice_cursors_repeat_by_the_key_repeat_and_the_frame_step() {
        // The cursor reads the 4-dir code with key repeat:
        // the press, then system variable 15's wait (16),
        // then every 16's (5), both divided by the frame step; each move
        // plays system variable 18's sound.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut prompt = command(102, &[0x03]);
        prompt.str_args = ["A", "B", "C"].map(wolf_parsers::WolfString::new).to_vec();
        let script = vec![prompt, command(499, &[])];
        let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, script))];
        for (frame_step, ticks, moves) in [(1, 27, 4), (2, 15, 5)] {
            let mut runner = EventRunner::new();
            runner.world.frame_step = frame_step;
            runner.world.databases.system = Some(crate::test_support::test_system_database());
            runner.world.variables.system.insert(18, 1);
            let mut player = Player::new(4, 4);
            talk(&mut runner, &mut player, &events, &world);
            runner.tick(&mut player, &held(None, false), &events, &world);
            runner.take_sounds();
            let down = held(Some(Direction::Down), false);
            for _ in 0..ticks {
                runner.tick(&mut player, &down, &events, &world);
            }
            // At a step of 1: ticks 0, 16, 21, 26; at 2: 0, 8, 10, 12, 14.
            let sounds = runner.take_sounds();
            assert_eq!(sounds.len(), moves, "step {frame_step}");
            assert!(
                sounds
                    .iter()
                    .all(|s| s.file == "SystemFile/SE_Cursor.ogg" && s.channel == -1)
            );
            let cursor = runner.interpreter.choices().map(|p| p.cursor);
            assert_eq!(cursor, Some(moves % 3), "step {frame_step}");
        }
    }

    /// A message followed by a Yes / No choice, as an action-key event.
    fn asked(question: &str) -> Vec<wolf_parsers::command::EventCommand> {
        let mut prompt = command(102, &[0x32]);
        prompt.str_args = ["Yes", "No"].map(wolf_parsers::WolfString::new).to_vec();
        let mut yes = message("Yes!");
        yes.branch_depth = 1;
        let mut no = message("No!");
        no.branch_depth = 1;
        vec![
            message(question),
            prompt,
            command(401, &[2]),
            yes,
            command(401, &[3]),
            no,
            command(499, &[]),
        ]
    }

    #[test]
    fn a_message_before_choices_shows_with_them_and_they_wait_for_the_typewriter() {
        // a 101 whose next command is a 102 sets that one up at
        // once, so both windows are open together; the choice window reads
        // no keys until the message is all shown.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            4,
            5,
            TRIGGER_ACTION_KEY,
            asked("Stay here a while longer?"),
        ))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let opened = talk(&mut runner, &mut player, &events, &world);
        assert!(matches!(
            opened,
            Some(InterpreterSignal::ShowChoices { .. })
        ));
        assert_eq!(runner.message(), Some("Stay here a while longer?"));
        assert!(!runner.shown_message().unwrap().is_complete());
        // A press of down while the text types does nothing...
        let down = held(Some(Direction::Down), false);
        for _ in 0..3 {
            runner.tick(&mut player, &down, &events, &world);
            assert!(!runner.shown_message().unwrap().is_complete());
            assert_eq!(runner.interpreter.choices().map(|p| p.cursor), Some(0));
        }
        // ...and once it is all shown the window answers new presses.
        type_out(&mut runner, &mut player, &events, &world);
        runner.tick(&mut player, &held(None, false), &events, &world);
        runner.tick(&mut player, &down, &events, &world);
        assert_eq!(runner.interpreter.choices().map(|p| p.cursor), Some(1));
        runner.tick(&mut player, &held(None, false), &events, &world);
        runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(runner.interpreter.choices(), None);
        assert_eq!(runner.message(), None, "the answer closes the message too");
        let picked = runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(picked, shown("No!"));
    }

    #[test]
    fn finishing_the_message_reveal_shows_it_without_the_typewriter() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![
                message("A fairly long line of text that types slowly\\.\\.\\!then more"),
                message("Bye"),
            ],
        ))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        runner.finish_message_reveal();
        assert!(runner.shown_message().is_none(), "no message, nothing done");
        talk(&mut runner, &mut player, &events, &world);
        assert!(!runner.shown_message().unwrap().is_complete());
        runner.finish_message_reveal();
        let held_message = runner.shown_message().unwrap();
        assert!(held_message.awaits_confirm(), "held at the `\\!`");
        assert!(!held_message.is_complete());
        // A fresh press releases the bang; finishing again completes the text.
        runner.tick(&mut player, &held(None, false), &events, &world);
        runner.tick(&mut player, &held(None, true), &events, &world);
        runner.finish_message_reveal();
        assert!(runner.shown_message().unwrap().is_complete());
        // A press closes it and the next message opens.
        runner.tick(&mut player, &held(None, false), &events, &world);
        let next = runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(next, None);
    }

    #[test]
    fn system_variable_20_follows_the_choice_cursor() {
        // the cursor row while a choice is
        // open, -1 before the first one and again after it closes.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            0,
            4,
            5,
            TRIGGER_ACTION_KEY,
            asked("Well?"),
        ))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        assert_eq!(runner.world.variables.system_var(20), -1, "at boot");
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(runner.world.variables.system_var(20), -1, "no window");
        talk(&mut runner, &mut player, &events, &world);
        assert_eq!(runner.world.variables.system_var(20), 0, "opened");
        type_out(&mut runner, &mut player, &events, &world);
        runner.tick(&mut player, &held(None, false), &events, &world);
        runner.tick(
            &mut player,
            &held(Some(Direction::Down), false),
            &events,
            &world,
        );
        assert_eq!(runner.world.variables.system_var(20), 1, "moved");
        runner.tick(&mut player, &held(None, false), &events, &world);
        runner.tick(&mut player, &held(None, true), &events, &world);
        assert_eq!(runner.world.variables.system_var(20), -1, "closed");
    }

    #[test]
    fn the_frame_step_scales_the_screen_countdowns_the_runner_ticks() {
        // at 30 frames a second the screen
        // tone and the transition finish in half the ticks.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let idle = |frame_step: u32, ticks: usize| {
            let mut runner = EventRunner::new();
            runner.world.frame_step = frame_step;
            runner.world.screen_tone.change([200, 100, 100], 3);
            let settings = crate::transition::Transition {
                image: None,
                frames: 4,
                wait: false,
            };
            runner.world.screen_transition.execute(&settings);
            let mut player = Player::new(4, 4);
            for _ in 0..ticks {
                runner.tick(&mut player, &held(None, false), &[], &world);
            }
            (
                runner.world.screen_tone.offsets(),
                runner.world.screen_transition.is_running(),
            )
        };
        assert_eq!(idle(1, 2), ([64, 0, 0], true));
        assert_eq!(idle(2, 2), ([128, 0, 0], false));
        assert_eq!(idle(2, 3), ([255, 0, 0], false), "arrived a tick later");
        assert_eq!(idle(1, 5), ([255, 0, 0], false));
    }

    #[test]
    fn events_cannot_write_system_variable_20() {
        // The setter's case 18 for variable 20 only returns.
        let mut variables = crate::variables::VariableStore::default();
        let scope = EventScope {
            map_id: 1,
            event_id: 1,
        };
        assert!(!variables.set_int(scope, 9_000_020, 5));
        assert_eq!(variables.system_var(20), -1);
    }

    // ---- autorun and parallel map events -----------------------------------

    #[test]
    fn autorun_map_events_start_by_themselves_and_restart_while_shown() {
        // Event 4 (autorun) counts its passes in V[0]; on the third pass it
        // sets its self variable 0, which hides the page. Event 2 is also
        // autorun but its page needs V[9] == 1: the first shown by map order
        // wins, and map events go before autorun common events. Each end
        // starts the next in the same tick, pages brought up to date first.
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
            vec![command(121, &[2_000_002, 1, 0, 0x100]), command(180, &[1])],
        );
        let mut runner = runner_with(&[common]);
        let mut player = Player::new(4, 4);
        let left = held(Some(Direction::Left), false);
        let signal = runner.tick(&mut player, &left, &events, &world);
        assert_eq!(signal, Some(InterpreterSignal::Completed));
        assert_eq!(v(&runner, 0), 3, "three passes, restarted at each end");
        assert_eq!(v(&runner, 2), 1, "then, hidden, the common event");
        assert!(runner.is_busy(), "in its wait");
        assert_eq!((player.tile_x, player.is_moving), (4, false), "held");
        // The other autorun event shows its page once V[9] == 1; it starts
        // when the common event's pass ends, before the common event again.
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
        assert_eq!(v(&runner, 2), 1);
    }

    #[test]
    fn autorun_pages_that_end_at_once_stop_at_the_frame_limit() {
        // An empty autorun page ends and restarts at once, as long as it is
        // shown; Game.exe gives up on the frame at 5,000,000 commands.
        // Each run counts one command, its list end.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(0, 1, 1, TRIGGER_AUTORUN, Vec::new())];
        let mut runner = EventRunner::new();
        runner.frame_command_limit = 50;
        let mut player = Player::new(4, 4);
        let before = runner.interpreter.executed();
        let signal = runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(signal, Some(InterpreterSignal::Completed));
        assert_eq!(runner.interpreter.executed() - before, 50);
        assert!(!runner.is_busy());
        assert_eq!((player.tile_x, player.is_moving), (4, false), "held");
    }

    #[test]
    fn system_variable_108_counts_each_frame_from_zero() {
        // Game.exe resets its command counter at the start of every frame;
        // the count of the frame just run stays readable until the next.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(0, 1, 1, TRIGGER_AUTORUN, Vec::new())];
        let mut runner = EventRunner::new();
        runner.frame_command_limit = 50;
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(runner.world.variables.system_var(108), 50);
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(runner.world.variables.system_var(108), 50, "reset, not 100");
        let idle = &mut EventRunner::new();
        idle.world.variables.frame_commands = 9;
        idle.tick(&mut player, &held(None, false), &[], &world);
        assert_eq!(idle.world.variables.system_var(108), 0);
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
        let greeter = visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, vec![message("Hi")]));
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
        // Each pass ends one tick after it starts, and its end starts the
        // next pass at once: one pass per tick.
        assert_eq!(v(&runner, 0), 10, "restarts after each pass");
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
        assert_eq!(v(&runner, 0), 11);
    }

    #[test]
    fn a_hero_route_reads_the_common_selves_of_the_common_event_that_issued_it() {
        // CE 40's shape: a parallel common event steps the hero with
        // `54 [CSelf54, CSelf55]`. The route runs later, in the hero's own
        // scope, yet its variables follow the common event: read raw they
        // pointed far right, read as 0 up and left; here they say (4, 8),
        // straight down from the hero.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let step = triggered_common_event(
            5,
            0x23,
            2_000_000,
            0,
            vec![move_route(-2, ROUTE_SKIP, &[(54, &[1_600_054, 1_600_055])])],
        );
        let mut runner = runner_with(&[step]);
        runner.world.common_selves.get_mut(5).set_int(54, 4);
        runner.world.common_selves.get_mut(5).set_int(55, 8);
        // Another common event's variables are not the ones read.
        runner.world.common_selves.get_mut(6).set_int(54, 0);
        runner.world.common_selves.get_mut(6).set_int(55, 0);
        let mut player = Player::new(4, 4);
        hold_for(&mut runner, &mut player, held(None, false), &[], &world, 40);
        assert_eq!(player.tile_x, 4, "never sideways");
        assert!(player.tile_y > 4, "down, not up: y = {}", player.tile_y);
    }

    #[test]
    fn system_variable_12_follows_the_open_message() {
        // "Message Showing?" is 1 from the tick a message opens
        // until the tick it closes, and "Event Active?" holds meanwhile.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = runner_with(&[]);
        let events = [visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("Hi")],
        ))];
        let mut player = Player::new(4, 4);
        let (none, confirm) = (held(None, false), held(None, true));
        let showing = |runner: &EventRunner| runner.world.variables.system_var(12);

        runner.tick(&mut player, &none, &events, &world);
        assert_eq!(showing(&runner), 0);
        runner.tick(&mut player, &confirm, &events, &world);
        assert_eq!(
            runner.tick(&mut player, &none, &events, &world),
            shown("Hi")
        );
        assert_eq!(showing(&runner), 1, "the tick the message opens");
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!(showing(&runner), 1);
        assert_eq!(runner.world.variables.system_var(13), 1);
        // The press closes the window within its tick.
        runner.tick(&mut player, &confirm, &events, &world);
        assert_eq!(showing(&runner), 0, "the tick the window closes");
        runner.tick(&mut player, &none, &events, &world);
        runner.tick(&mut player, &none, &events, &world);
        assert!(!runner.is_busy());
        assert_eq!(
            (showing(&runner), runner.world.variables.system_var(13)),
            (0, 0)
        );
    }

    #[test]
    fn system_variable_12_ignores_a_choice_prompt() {
        // Only a message writes "Message Showing?": the
        // title screen's choices must not wake the message-window picture.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut prompt = command(102, &[0x32]);
        prompt.str_args = ["Yes", "No"].map(wolf_parsers::WolfString::new).to_vec();
        let script = vec![
            prompt,
            command(401, &[2]),
            command(401, &[3]),
            command(499, &[]),
        ];
        let events = [visible(test_event(0, 4, 5, TRIGGER_ACTION_KEY, script))];
        let mut runner = EventRunner::new();
        let mut player = Player::new(4, 4);
        let started = talk(&mut runner, &mut player, &events, &world);
        assert!(matches!(
            started,
            Some(InterpreterSignal::ShowChoices { .. })
        ));
        for _ in 0..3 {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        assert!(runner.interpreter.has_prompt());
        assert_eq!(runner.world.variables.system_var(12), 0);
    }

    #[test]
    fn character_variables_move_the_hero() {
        // Sample Game CE 39 turns the hero by writing 9180006 and clears its
        // pixel offset through 9180007; the hero's fields read back.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = runner_with(&[]);
        let events = [visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![
                command(121, &[9_180_006, 6, 0, 0]),
                command(121, &[9_180_007, 1, 0, 0]),
                command(121, &[9_180_008, -1, 0, 0]),
                command(121, &[2_000_005, 9_180_000, 0, 0]),
                command(121, &[2_000_006, 9_180_001, 0, 0]),
                command(121, &[2_000_007, 9_180_006, 0, 0]),
                command(121, &[2_000_008, 9_180_007, 0, 0]),
            ],
        ))];
        let mut player = Player::new(4, 4);
        let (none, confirm) = (held(None, false), held(None, true));
        runner.tick(&mut player, &confirm, &events, &world);
        for _ in 0..3 {
            runner.tick(&mut player, &none, &events, &world);
        }
        assert!(!runner.is_busy());
        assert_eq!((v(&runner, 5), v(&runner, 6)), (4, 4), "the hero's tile");
        assert_eq!((v(&runner, 7), v(&runner, 8)), (6, 1), "read back at once");
        assert_eq!(player.facing, Direction::Right);
        assert_eq!(player.pixel, (1, -1));
        // The fields follow the player on.
        player.facing = Direction::Up;
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!(runner.world.variables.hero.facing, 8);
    }

    // ---- reads of the basic keys, by where the command ran -----------------

    const POLL_BASIC: i32 = 0x01;
    const WAIT_BASIC: i32 = 0x81;

    fn key_reads_of(runner: &mut EventRunner, input: &InputSnapshot) -> BasicKeyReads {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        runner.tick(&mut Player::new(4, 4), input, &[], &world);
        runner.world.basic_key_reads
    }

    #[test]
    fn a_plain_map_reads_no_basic_keys() {
        let mut runner = runner_with(&[]);
        assert_eq!(
            key_reads_of(&mut runner, &held(None, false)),
            BasicKeyReads::default()
        );
    }

    #[test]
    fn a_parallel_common_event_polling_the_keys_is_not_the_main_event() {
        // Parallel while V[9] == 0, polling the basic keys each tick.
        let poll = triggered_common_event(
            1,
            0x23,
            2_000_009,
            0,
            vec![command(123, &[2_000_000, POLL_BASIC])],
        );
        let mut runner = runner_with(&[poll]);
        for _ in 0..3 {
            assert_eq!(
                key_reads_of(&mut runner, &held(None, false)),
                BasicKeyReads {
                    main: None,
                    parallel: Some(BasicKeyRead::Polled),
                }
            );
        }
        assert!(!runner.is_busy());
    }

    #[test]
    fn the_mouse_is_polled_only_by_the_ticks_that_read_it() {
        // Parallel while V[9] == 0, polling the mouse's left button.
        const POLL_MOUSE_LEFT: i32 = 0x20310;
        let poll = triggered_common_event(
            1,
            0x22,
            2_000_009,
            0,
            vec![command(123, &[2_000_000, POLL_MOUSE_LEFT])],
        );
        let mut runner = runner_with(&[poll]);
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let tick = |runner: &mut EventRunner| {
            runner.tick(&mut Player::new(4, 4), &held(None, false), &[], &world);
            runner.world.mouse_polled
        };
        assert!(tick(&mut runner));
        assert!(tick(&mut runner));
        // The game stops reading it: the flag is down within a tick, and stays down.
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_009, 1);
        tick(&mut runner);
        assert!(!tick(&mut runner));
        assert!(!tick(&mut runner));
    }

    #[test]
    fn the_main_event_waiting_for_a_basic_key_is_told_until_the_wait_ends() {
        // Autorun while V[9] == 0: one 4-Dir key wait.
        let wait = triggered_common_event(
            1,
            0x21,
            2_000_009,
            0,
            vec![command(123, &[2_000_000, WAIT_BASIC])],
        );
        let mut runner = runner_with(&[wait]);
        let waiting = BasicKeyReads {
            main: Some(BasicKeyRead::Waiting),
            parallel: None,
        };
        assert_eq!(key_reads_of(&mut runner, &held(None, false)), waiting);
        // The wait holds the event: every tick is a read.
        assert_eq!(key_reads_of(&mut runner, &held(None, false)), waiting);
        assert!(runner.is_busy());
        // The autorun must not restart once it ends; the press answers the
        // wait (a read of this tick) and the next tick reads nothing.
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_009, 1);
        let down = held(Some(Direction::Down), false);
        assert_eq!(key_reads_of(&mut runner, &down), waiting);
        assert_eq!(
            key_reads_of(&mut runner, &held(None, false)),
            BasicKeyReads::default()
        );
        assert!(!runner.is_busy());
    }

    #[test]
    fn a_main_poll_and_a_parallel_poll_of_one_tick_are_kept_apart() {
        let main = triggered_common_event(
            1,
            0x21,
            2_000_009,
            0,
            vec![command(123, &[2_000_000, POLL_BASIC])],
        );
        let side = triggered_common_event(
            2,
            0x23,
            2_000_009,
            0,
            vec![command(123, &[2_000_001, POLL_BASIC])],
        );
        let mut runner = runner_with(&[main, side]);
        assert_eq!(
            key_reads_of(&mut runner, &held(None, false)),
            BasicKeyReads {
                main: Some(BasicKeyRead::Polled),
                parallel: Some(BasicKeyRead::Polled),
            }
        );
    }

    #[test]
    fn a_keyboard_or_mouse_read_is_not_a_basic_key_read() {
        // Device 1 (keyboard), any key; device 3 (mouse), left button.
        for flags in [0x101, 0x20310] {
            let poll = triggered_common_event(
                1,
                0x23,
                2_000_009,
                0,
                vec![command(123, &[2_000_000, flags])],
            );
            let mut runner = runner_with(&[poll]);
            assert_eq!(
                key_reads_of(&mut runner, &held(None, false)),
                BasicKeyReads::default(),
                "{flags:#x}"
            );
        }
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
        let events = [visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![message("Hi")],
        ))];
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
        // The press closes the window; the event ends on the next tick.
        assert_eq!(runner.tick(&mut player, &confirm, &events, &world), None);
        assert_eq!(
            runner.tick(&mut player, &none, &events, &world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!((v(&runner, 5), v(&runner, 6)), (1, 6));
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!((v(&runner, 5), v(&runner, 6)), (0, 7));
    }

    #[test]
    fn map_info_gives_command_124_the_screen_shadow_and_tag() {
        // A 320 x 240 screen over the 9 x 9 floor, whose 144-pixel
        // map is centered (camera -88, -48); the wall at (6, 2) is tagged 7.
        let (map, mut tileset) = floor();
        tileset.tag_numbers[crate::collision::BASE_TILE_SLOT_OFFSET + 1] = 7;
        let world = MapCollision::new(&map, &tileset);
        let mut shadowed = test_event(3, 6, 2, 0, vec![]);
        shadowed.pages[0].shadow_graphic = 3;
        let mut unshadowed = test_event(4, 1, 1, 0, vec![]);
        unshadowed.pages[0].shadow_graphic = 0xFF;
        let events = [shadowed, unshadowed];
        let mut runner = runner_with(&[]);
        runner.tile_size = 16;
        runner.world.variables.system.insert(116, 320);
        runner.world.variables.system.insert(117, 240);
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        let info = &runner.world.map_info;
        assert_eq!((info.tile_size, info.camera), (16, (-88, -48)));
        let read = |c: &CharacterInfo, f| info.character_field(c, f);
        // The hero's tile (4, 4) is x 64..80, y 64..80 on the map.
        assert_eq!(read(&info.hero, 6), Some(72 + 88));
        assert_eq!(read(&info.hero, 7), Some(80 + 48));
        assert_eq!([8, 9].map(|f| read(&info.hero, f)), [Some(0), Some(0)]);
        assert_eq!([8, 9].map(|f| read(&info.events[0], f)), [Some(3), Some(7)]);
        assert_eq!(read(&info.events[1], 8), Some(-1), "255 is no shadow");
    }

    /// A runner on the 9 x 9 floor with 16-pixel tiles and a 320 x 240 screen,
    /// ticked once so the snapshot holds the characters at rest.
    fn floor_runner(events: &[WolfMapEvent], player: &mut Player) -> EventRunner {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut runner = runner_with(&[]);
        runner.tile_size = 16;
        runner.world.variables.system.insert(116, 320);
        runner.world.variables.system.insert(117, 240);
        runner.reset_actors(events);
        runner.tick(player, &held(None, false), events, &world);
        runner
    }

    #[test]
    fn a_hero_mid_step_is_read_at_its_drawn_pixel_in_quarter_pixels() {
        // A half-tile step right over 3 ticks is 8 / 3 pixels a tick: after
        // one tick the hero is drawn at 64 + 2.67 px, which is 266.67 quarter
        // pixels and reads as 267 (rounded to the nearest), while its
        // half-tile position already is the destination.
        let mut player = Player::new(4, 4);
        let mut runner = floor_runner(&[], &mut player);
        let at_rest = runner.world.map_info.clone();
        assert_eq!(at_rest.hero.quarter_pixel, (256, 256));
        assert!(player.begin_step_to(HalfPoint { x: 9, y: 8 }, 3));
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        runner.tick(&mut player, &held(None, false), &[], &world);
        let info = &runner.world.map_info;
        assert_eq!(info.hero.position, HalfPoint { x: 9, y: 8 });
        assert_eq!(info.hero.quarter_pixel, (267, 256));
        let camera = info.camera;
        assert_eq!(
            info.character_field(&info.hero, 6),
            Some((267 - 4 * camera.0) / 4 + 8)
        );
        assert_eq!(
            info.character_field(&info.hero, 7),
            Some((256 - 4 * camera.1) / 4 + 16)
        );
    }

    #[test]
    fn a_walking_map_event_is_read_at_its_drawn_pixel_in_quarter_pixels() {
        // The same for a map event, which Game.exe draws and reads by the
        // same position as the hero: 12 half tiles is 96 px, a third of a
        // half-tile step later 98.67 px, which is 394.67 quarter pixels.
        let events = [visible(test_event(5, 6, 6, 0, Vec::new()))];
        let mut player = Player::new(1, 1);
        let mut runner = floor_runner(&events, &mut player);
        assert_eq!(runner.world.map_info.events[0].quarter_pixel, (384, 384));
        assert!(
            runner.actors[0]
                .body
                .begin_step_to(HalfPoint { x: 13, y: 12 }, 3)
        );
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        runner.tick(&mut player, &held(None, false), &events, &world);
        let info = &runner.world.map_info;
        assert_eq!(info.events[0].position, HalfPoint { x: 13, y: 12 });
        assert_eq!(info.events[0].quarter_pixel, (395, 384));
        let camera = info.camera;
        assert_eq!(
            info.character_field(&info.events[0], 6),
            Some((395 - 4 * camera.0) / 4 + 8)
        );
    }

    #[test]
    fn the_scroll_moves_the_camera_and_a_lock_pins_it() {
        // A 640 x 480 map under a 320 x 240 screen, so the camera follows.
        let tiles = vec![0; 40 * 30];
        let big = map(40, 30, &[&tiles]);
        let tileset = tileset(&[]);
        let world = MapCollision::new(&big, &tileset);
        let mut runner = runner_with(&[]);
        runner.tile_size = 16;
        runner.world.variables.system.insert(116, 320);
        runner.world.variables.system.insert(117, 240);
        let mut player = Player::new(20, 15);
        let none = held(None, false);
        runner.tick(&mut player, &none, &[], &world);
        // Centered on tile (20, 15): (328 - 160, 248 - 120).
        assert_eq!(runner.world.map_info.camera, (168, 128));
        runner.world.screen_scroll.scroll_by(0, -32, SCROLL_INSTANT);
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (168, 96));
        runner.world.screen_scroll.lock();
        runner.tick(&mut player, &none, &[], &world);
        player.tile_x = 22;
        player.target_x = 22;
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (168, 96), "pinned");
        runner.world.screen_scroll.unlock();
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (200, 96));
    }

    /// The UTF-8 3.x game map 187's event 5 ("かめらくん"): X starts at 240, drifts one
    /// pixel left every 3 frames; Y starts at 2.
    fn camera_loop() -> WolfMapEvent {
        let label = || EventCommand {
            str_args: vec![WolfString::new("a")],
            ..command(212, &[])
        };
        test_event(
            5,
            1,
            1,
            TRIGGER_PARALLEL,
            vec![
                command(121, &[1_100_000, 240, 0, 0]),
                command(121, &[1_100_001, 2, 0, 0]),
                label(),
                command(121, &[1_100_000, 1, 0, 0x200]),
                command(121, &[9_000_104, 1_100_000, 0, 0]),
                command(121, &[9_000_105, 1_100_001, 0, 0]),
                command(180, &[3]),
                EventCommand {
                    str_args: vec![WolfString::new("a")],
                    ..command(213, &[])
                },
            ],
        )
    }

    fn big_map_runner() -> (EventRunner, WolfMap, WolfTileSet) {
        let tiles = vec![0; 40 * 30];
        let mut runner = runner_with(&[]);
        runner.tile_size = 16;
        runner.world.variables.system.insert(116, 320);
        runner.world.variables.system.insert(117, 240);
        (runner, map(40, 30, &[&tiles]), tileset(&[]))
    }

    #[test]
    fn a_locked_camera_follows_the_camera_variables_a_loop_writes() {
        let (mut runner, big, tileset) = big_map_runner();
        let world = MapCollision::new(&big, &tileset);
        let events = [camera_loop()];
        let mut player = Player::new(20, 15);
        let none = held(None, false);
        runner.world.screen_scroll.lock();
        runner.tick(&mut player, &none, &events, &world);
        // The write lands in the tick it is made: 240 - 1.
        assert_eq!(runner.world.map_info.camera, (239, 2));
        let mut seen = vec![runner.world.map_info.camera.0];
        for _ in 0..8 {
            runner.tick(&mut player, &none, &events, &world);
            seen.push(runner.world.map_info.camera.0);
        }
        // One pixel every 3 frames.
        assert_eq!(seen, [239, 239, 239, 238, 238, 238, 237, 237, 237]);
        // The hero walking does not move a locked camera.
        player.tile_x = 25;
        player.target_x = 25;
        runner.tick(&mut player, &none, &events, &world);
        assert_eq!(runner.world.map_info.camera.0, 236);
        // The variables read the camera back.
        assert_eq!(runner.world.variables.system_var(104), 236);
        assert_eq!(runner.world.variables.system_var(105), 2);
    }

    #[test]
    fn an_unlocked_camera_write_lasts_one_frame_and_the_hero_takes_over() {
        let (mut runner, big, tileset) = big_map_runner();
        let world = MapCollision::new(&big, &tileset);
        let mut player = Player::new(20, 15);
        let none = held(None, false);
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (168, 128));
        let scope = trigger_scope(1);
        runner.world.variables.set_int(scope, 9_000_104, 100);
        runner.world.variables.set_int(scope, 9_000_105, 9_999);
        assert_eq!(runner.world.variables.system_var(104), 100, "read at once");
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (100, 241));
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (168, 128));
        assert_eq!(runner.world.variables.system_var(104), 168);
    }

    #[test]
    fn a_locked_camera_goes_back_to_the_hero_after_an_unlock() {
        let (mut runner, big, tileset) = big_map_runner();
        let world = MapCollision::new(&big, &tileset);
        let mut player = Player::new(20, 15);
        let none = held(None, false);
        runner.tick(&mut player, &none, &[], &world);
        runner.world.screen_scroll.lock();
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 9_000_104, 10);
        runner.tick(&mut player, &none, &[], &world);
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (10, 128));
        runner.world.screen_scroll.unlock();
        runner.tick(&mut player, &none, &[], &world);
        assert_eq!(runner.world.map_info.camera, (168, 128));
    }

    #[test]
    fn resetting_the_game_drops_events_and_state_but_keeps_the_settings() {
        // Command 174: the game restarts from its boot state; what
        // the host configured stays.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let autorun = triggered_common_event(
            5,
            0x21,
            2_000_001,
            1,
            vec![message("Hi"), command(121, &[2_000_000, 1, 0, 0])],
        );
        let mut runner = runner_with(&[autorun]);
        runner.tile_size = 32;
        runner.world.frame_step = 2;
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_001, 1);
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &[], &world);
        assert!(runner.is_busy());
        runner.reset_game();
        assert!(!runner.is_busy());
        assert_eq!(v(&runner, 1), 0, "variables are gone");
        assert_eq!(runner.world.common_events.len(), 1);
        assert_eq!((runner.tile_size, runner.world.frame_step), (32, 2));
    }

    #[test]
    fn a_parallel_event_force_closes_the_main_events_message() {
        // Command 105 closes the one message window, whichever
        // event opened it; the autorun event then goes on without a press.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let autorun = triggered_common_event(
            5,
            0x21,
            2_000_001,
            1,
            vec![
                message("Hi"),
                command(121, &[2_000_000, 1, 0, 0]),
                command(121, &[2_000_001, 0, 0, 0]),
            ],
        );
        let closer = triggered_common_event(
            6,
            0x23,
            2_000_002,
            0,
            vec![command(180, &[3]), command(105, &[0])],
        );
        let mut runner = runner_with(&[autorun, closer]);
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_001, 1);
        let mut player = Player::new(4, 4);
        let mut shown_ticks = 0;
        for _ in 0..12 {
            runner.tick(&mut player, &held(None, false), &[], &world);
            if runner.message().is_some() {
                shown_ticks += 1;
            }
        }
        assert!(shown_ticks > 0, "the message opened");
        assert_eq!(runner.message(), None);
        assert_eq!(v(&runner, 0), 1, "the event went on without a press");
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
                x: 14,
                y: 4,
                flags: 0,
                direction: None,
            })
        );
        assert_eq!(
            runner.tick(&mut player, &held(None, false), &[], &world),
            None
        );
    }

    /// Closes the open message (release until it is typed out, then a
    /// press the window takes after the hero's input) and returns the next
    /// tick's signal.
    fn confirm(
        runner: &mut EventRunner,
        player: &mut Player,
        events: &[WolfMapEvent],
        world: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        type_out(runner, player, events, world);
        assert_eq!(runner.tick(player, &held(None, true), events, world), None);
        runner.tick(player, &held(None, false), events, world)
    }

    #[test]
    fn reserved_common_events_start_next_and_drop_waiting_marks() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        // Event 3 marks event 4 (`211 [4]`), reserves common event 5, then
        // speaks; the reserved event runs when it ends, before event 4,
        // whose action-key mark it drops.
        let events = [
            visible(test_event(
                3,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![command(211, &[4]), command(211, &[500_005]), message("A")],
            )),
            test_event(4, 0, 0, TRIGGER_ACTION_KEY, vec![message("Marked")]),
        ];
        let reserved = test_common_event(5, "Reserved", 0, 0, None, vec![message("Reserved")]);
        let mut runner = runner_with(&[reserved]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        // Both 211 run on to the message in one turn.
        assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("A"));
        assert_eq!(runner.world.reserved_common_event, Some(5));
        let idle = held(None, false);
        assert_eq!(
            confirm(&mut runner, &mut player, &events, &world),
            shown("Reserved"),
            "started in the same tick"
        );
        assert_eq!(runner.interpreter.root_common_event(), Some(5));
        assert_eq!(runner.world.reserved_common_event, None);
        assert_eq!(
            confirm(&mut runner, &mut player, &events, &world),
            Some(InterpreterSignal::Completed)
        );
        for _ in 0..3 {
            assert_eq!(runner.tick(&mut player, &idle, &events, &world), None);
        }
        assert!(!runner.is_busy(), "event 4's mark was dropped");
    }

    #[test]
    fn reservations_relative_to_the_running_common_event() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        // Event 3 calls common event 10, which reserves "the next one"
        // (600101, as CE 126 opens the menu): 11.
        let events = [visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![command(210, &[500_010, 0])],
        ))];
        let caller = test_common_event(10, "Caller", 0, 0, None, vec![command(211, &[600_101])]);
        let next = test_common_event(11, "Next", 0, 0, None, vec![message("Next")]);
        let filler: Vec<_> = (0..10)
            .map(|id| test_common_event(id, "Filler", 0, 0, None, Vec::new()))
            .collect();
        let mut common = filler;
        common.extend([caller, next]);
        let mut runner = runner_with(&common);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        // The 211 runs on and the caller ends; the reserved event starts
        // in the same tick.
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("Next")
        );
        assert_eq!(runner.world.reserved_common_event, None);
    }

    #[test]
    fn command_211_marks_map_events_to_start() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        // Event 7, far from the hero, starts after event 3 ends; missing
        // and negative IDs mark nothing.
        let events = [
            visible(test_event(
                3,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![command(211, &[7]), command(211, &[99]), command(211, &[-1])],
            )),
            visible(test_event(
                7,
                2,
                3,
                TRIGGER_ACTION_KEY,
                vec![message("Seven")],
            )),
        ];
        let mut runner = runner_with(&[]);
        runner.character_settings.diagonal_sprites = true;
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        // The three 211 run in one turn and event 7 starts as
        // event 3 ends.
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("Seven")
        );
        assert_eq!(runner.interpreter.event_id(), Some(7));
        // It turned toward the hero, down-right of it.
        assert_eq!(runner.actors[1].body.facing, Direction::DownRight);
        assert_eq!(
            confirm(&mut runner, &mut player, &events, &world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(runner.actors[1].body.facing, Direction::Down, "put back");
    }

    #[test]
    fn started_events_face_the_hero_until_they_end() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let talker = visible(test_event(3, 4, 5, TRIGGER_ACTION_KEY, vec![message("Hi")]));
        let mut fixed = talker.clone();
        fixed.pages[0].flags |= page_options::FIXED_DIRECTION;
        for (event, during) in [(talker, Direction::Up), (fixed, Direction::Down)] {
            let events = [event];
            let mut runner = runner_with(&[]);
            runner.reset_actors(&events);
            let mut player = Player::new(4, 4);
            assert_eq!(talk(&mut runner, &mut player, &events, &world), shown("Hi"));
            assert_eq!(runner.actors[0].body.facing, during);
            assert_eq!(
                confirm(&mut runner, &mut player, &events, &world),
                Some(InterpreterSignal::Completed)
            );
            assert_eq!(
                runner.actors[0].body.facing,
                Direction::Down,
                "its own again"
            );
        }
        // Autorun events do not turn.
        let mut autorun = visible(test_event(3, 4, 5, TRIGGER_AUTORUN, vec![message("Auto")]));
        autorun.pages[0].direction = 4;
        let events = [autorun];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        let idle = held(None, false);
        assert_eq!(
            runner.tick(&mut player, &idle, &events, &world),
            shown("Auto")
        );
        assert_eq!(runner.actors[0].body.facing, Direction::Left);
    }

    /// Command 121 adding `by` to `V[n]`.
    fn add(n: i32, by: i32) -> wolf_parsers::EventCommand {
        command(121, &[2_000_000 + n, by, 0, 0x100])
    }

    #[test]
    fn erased_events_fade_out_stop_starting_and_come_back_on_map_load() {
        // Event 3 erases event 7 over 4 frames (`173 [7, 4]`).
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(
                3,
                4,
                5,
                TRIGGER_ACTION_KEY,
                vec![command(173, &[7, 4]), command(211, &[7])],
            )),
            visible(test_event(
                7,
                5,
                4,
                TRIGGER_ACTION_KEY,
                vec![message("Seven")],
            )),
        ];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        assert!(runner.actors[1].is_erasing());
        assert_eq!(runner.actors[1].opacity, 255, "4 · 255 / 4");
        // The map update of each later frame steps the fade
        // (`start · remaining / total`); 211 marks nothing meanwhile.
        let idle = held(None, false);
        let mut opacities = Vec::new();
        for _ in 0..4 {
            runner.tick(&mut player, &idle, &events, &world);
            opacities.push(runner.actors[1].opacity);
        }
        assert_eq!(opacities, [191, 127, 63, 0]);
        assert!(!runner.is_busy(), "211 marked nothing");
        assert!(runner.active_page(&events[1]).is_some(), "still shown");
        assert!(runner.solid_event_tiles(&events).contains(&(5, 4)));
        // Facing it, the action key starts nothing.
        player.facing = Direction::Right;
        let start = |runner: &mut EventRunner, player: &mut Player| {
            runner.tick(player, &idle, &events, &world);
            talk(runner, player, &events, &world)
        };
        assert!(runner.actors[1].is_erasing() && !runner.actors[1].is_erased());
        assert_eq!(start(&mut runner, &mut player), None);
        assert!(!runner.is_busy());
        // At 0 the next map update erased it: no page, not solid.
        assert!(runner.actors[1].is_erased());
        assert_eq!(runner.active_page(&events[1]), None);
        assert_eq!(runner.shown_page_index_at(1, &events[1]), None);
        assert!(!runner.may_start(1), "an erased event starts nothing");
        assert!(!runner.solid_event_tiles(&events).contains(&(5, 4)));
        assert_eq!(start(&mut runner, &mut player), None);
        // Loading the map again brings it back.
        runner.reset_actors(&events);
        assert!(!runner.actors[1].is_erasing());
        runner.tick(&mut player, &idle, &events, &world);
        assert_eq!(
            talk(&mut runner, &mut player, &events, &world),
            shown("Seven")
        );
    }

    #[test]
    fn erasing_an_event_stops_its_forced_route_from_version_3692_on() {
        // Event 3 erases event 7 (`173 [7, 60]`) while 7 walks a forced
        // route up the map. From Ver 3.692 the route stops at the command;
        // below, it plays on while the event fades.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(
                3,
                1,
                1,
                TRIGGER_ACTION_KEY,
                vec![command(173, &[7, 60])],
            )),
            visible(test_event(7, 5, 6, TRIGGER_PARALLEL, Vec::new())),
        ];
        let walked = |adjusted_version: i32| {
            let mut runner = runner_with(&[]);
            runner.adjusted_version = adjusted_version;
            runner.reset_actors(&events);
            runner.actors[1].force_route(hero_route(&[3, 3, 3, 3, 3, 3]));
            let mut player = Player::new(2, 1);
            player.facing = Direction::Left;
            let idle = held(None, false);
            runner.tick(&mut player, &idle, &events, &world);
            talk(&mut runner, &mut player, &events, &world);
            assert!(runner.actors[1].is_erasing(), "the erase was applied");
            for _ in 0..40 {
                runner.tick(&mut player, &idle, &events, &world);
            }
            (
                runner.actors[1].has_forced_route(),
                runner.actors[1].position(),
            )
        };
        let start = {
            let mut runner = runner_with(&[]);
            runner.reset_actors(&events);
            runner.actors[1].position()
        };
        let (still_forced, at) = walked(369);
        assert!(!still_forced, "the route is gone");
        assert!(at.y >= start.y - 2, "stopped within a step or two: {at:?}");
        let (_, old) = walked(368);
        assert!(
            old.y < at.y,
            "an older game's route plays on: {old:?} vs {at:?}"
        );
    }

    #[test]
    fn events_erasing_themselves_end_and_never_restart() {
        // An autorun event erasing itself at once (`173 [-1, 0]`): the event
        // ends there, its opacity is 0 at once, and it is not
        // started again while its page holds.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            3,
            1,
            1,
            TRIGGER_AUTORUN,
            vec![add(1, 1), command(173, &[-1, 0]), add(2, 1)],
        ))];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        let idle = held(None, false);
        assert_eq!(
            runner.tick(&mut player, &idle, &events, &world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!((v(&runner, 1), v(&runner, 2)), (1, 0), "ended at 173");
        assert_eq!(runner.actors[0].opacity, 0);
        for _ in 0..5 {
            runner.tick(&mut player, &idle, &events, &world);
        }
        assert_eq!(v(&runner, 1), 1, "never restarted");
        assert!(runner.actors[0].is_erased());
    }

    #[test]
    fn erasing_stops_a_parallel_page() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        // Event 3 counts each frame and erases itself on its third pass.
        let events = [test_event(
            3,
            1,
            1,
            TRIGGER_PARALLEL,
            vec![
                add(1, 1),
                command(111, &[1, 2_000_001, 3, 2]),
                at(0, command(401, &[1])),
                at(1, command(173, &[-1, 2])),
                at(1, command(0, &[])),
                at(0, command(499, &[])),
            ],
        )];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        for _ in 0..8 {
            runner.tick(&mut player, &held(None, false), &events, &world);
        }
        assert_eq!(v(&runner, 1), 3, "no pass after the erase");
        assert!(runner.actors[0].is_erased());
    }

    #[test]
    fn transitions_freeze_then_fade_holding_waiting_events() {
        // 160 sets 3 frames with "(Wait)" (bit 16), 161 freezes, 162 fades,
        // all in one turn; the next command's check holds the
        // event until the fade has ended.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(
            3,
            1,
            1,
            TRIGGER_AUTORUN,
            vec![
                command(160, &[-1, 0x1_0003]),
                command(161, &[]),
                command(162, &[]),
                add(1, 1),
                command(173, &[-1, 0]),
            ],
        )];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        let idle = held(None, false);
        let mut states = Vec::new();
        for _ in 0..5 {
            let signal = runner.tick(&mut player, &idle, &events, &world);
            let screen = runner.world.screen_transition;
            states.push((
                screen.frozen,
                screen.overlay().map(|o| o.alpha),
                v(&runner, 1),
                signal == Some(InterpreterSignal::Completed),
            ));
        }
        assert_eq!(
            states,
            [
                (false, Some(85), 0, false), // 160, 161, 162: drawn 1 of 3
                (false, Some(0), 0, false),  // held
                (false, None, 0, false),     // held; the fade ends
                (false, None, 1, true),      // goes on
                (false, None, 1, false),
            ]
        );
    }

    #[test]
    fn loading_a_save_ends_the_event_and_moves_the_hero() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let memory = crate::save::MemorySaves::new();
        let mut saved = crate::save::SaveData {
            map_id: 4,
            position: (2, 3),
            direction: 8,
            ..crate::save::SaveData::default()
        };
        saved.variables.globals.insert(5, 1);
        crate::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
        let events = [test_event(
            3,
            1,
            1,
            TRIGGER_AUTORUN,
            vec![command(220, &[1, 1]), add(1, 1)],
        )];
        let mut runner = runner_with(&[]);
        runner.world.saves = crate::save::Saves::new(Rc::new(memory));
        // The load runs a transition with command 160's settings.
        runner.world.transition.set(-1, 20, false);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        assert_eq!(
            runner.tick(&mut player, &held(None, false), &events, &world),
            Some(InterpreterSignal::GameLoaded {
                map_id: 4,
                x: 2,
                y: 3,
                direction: 8,
                events: Vec::new(),
                tiles: None,
                hero_opacity: None,
            })
        );
        assert_eq!((v(&runner, 5), v(&runner, 1)), (1, 0));
        assert!(runner.world.screen_transition.is_running());
    }

    #[test]
    fn loading_a_save_leaves_every_interpreter_idle() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let memory = crate::save::MemorySaves::new();
        let saved = crate::save::SaveData {
            map_id: 4,
            position: (2, 3),
            ..crate::save::SaveData::default()
        };
        crate::save::SaveFiles::write(&memory, "Save/SaveData01.sav", &saved.to_bytes());
        // A parallel common event and a parallel map event, both in a long
        // wait; the main event loads the save when talked to.
        let waiting = vec![command(180, &[100])];
        let parallel_common = triggered_common_event(1, 0x23, 2_000_000, 0, waiting.clone());
        let parallel_map = test_event(7, 1, 1, TRIGGER_PARALLEL, waiting);
        let talk_to_load = visible(test_event(
            3,
            4,
            5,
            TRIGGER_ACTION_KEY,
            vec![command(220, &[1, 1]), add(1, 1)],
        ));
        let events = [parallel_map, talk_to_load];
        let mut runner = runner_with(&[parallel_common]);
        runner.world.saves = crate::save::Saves::new(Rc::new(memory));
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        let (none, confirm) = (held(None, false), held(None, true));
        runner.tick(&mut player, &none, &events, &world);
        assert!(runner.parallel.is_running(1), "waiting");
        assert!(runner.parallel_events.is_running(7), "waiting");
        // Reservations pending when the load comes go with it.
        runner.world.reserved_common_event = Some(9);
        runner.world.start_requests.push(3);
        runner.tick(&mut player, &confirm, &events, &world);
        let signal = runner.tick(&mut player, &none, &events, &world);
        assert!(matches!(signal, Some(InterpreterSignal::GameLoaded { .. })));
        assert!(!runner.interpreter.is_running());
        assert!(!runner.parallel.is_running(1), "the common run is dropped");
        assert!(!runner.parallel_events.is_running(7), "the map run too");
        assert_eq!(runner.world.reserved_common_event, None);
        assert_eq!(runner.world.start_requests, Vec::<u32>::new());
        assert_eq!(v(&runner, 1), 0, "the event did not go on");
        // The next ticks start the parallel events over, from their first
        // command, not from the wait they were in.
        runner.tick(&mut player, &none, &events, &world);
        assert!(runner.parallel.is_running(1));
    }

    #[test]
    fn saved_events_go_back_where_a_save_had_them_by_id() {
        let events = [
            test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new()),
            test_event(7, 2, 2, TRIGGER_AUTORUN, Vec::new()),
        ];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let saved = |id, position, graphic: &str, direction| crate::save::SavedEvent {
            id,
            position,
            graphic: graphic.to_owned(),
            direction,
            erased: false,
            live: None,
            route_index: None,
        };
        runner.restore_events(
            &[
                saved(7, (9, 5), "CharaChip/Moved.png", 6),
                // An ID the map does not have, and the hero's.
                saved(99, (1, 1), "", 2),
                saved(-2, (1, 1), "", 2),
            ],
            &events,
        );
        let moved = &runner.actors[1];
        assert_eq!(moved.position(), HalfPoint { x: 9, y: 5 });
        assert_eq!(moved.body.facing, Direction::Right);
        assert_eq!(moved.sprite.as_deref(), Some("CharaChip/Moved.png"));
        let kept = &runner.actors[0];
        assert_eq!(kept.position(), HalfPoint::of_tile(1, 1));
        assert_eq!(kept.sprite, None);
    }

    #[test]
    fn a_saved_event_resumes_its_route_where_the_save_had_it() {
        let events = [
            test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new()),
            test_event(7, 2, 2, TRIGGER_AUTORUN, Vec::new()),
        ];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let saved = |id, route_index| crate::save::SavedEvent {
            id,
            position: (4, 4),
            graphic: String::new(),
            direction: 2,
            erased: false,
            live: None,
            route_index,
        };
        runner.restore_events(&[saved(3, Some(4)), saved(7, None)], &events);
        assert_eq!(runner.actors[0].route_index(), 4);
        // A save without the pointer leaves the route at its start.
        assert_eq!(runner.actors[1].route_index(), 0);
    }

    #[test]
    fn a_saved_event_keeps_the_page_graphic_and_a_facing_it_cannot_hold() {
        let mut events = [test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new())];
        events[0].pages[0].graphic_name = WolfString::new("CharaChip/Page.png");
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let before = runner.actors[0].body.facing;
        runner.restore_events(
            &[crate::save::SavedEvent {
                id: 3,
                position: (2, 2),
                graphic: "CharaChip/Page.png".to_owned(),
                direction: 0,
                erased: false,
                live: None,
                route_index: None,
            }],
            &events,
        );
        // The page's own sheet is not a route command 44 override.
        assert_eq!(runner.actors[0].sprite, None);
        assert_eq!(runner.actors[0].body.facing, before);
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 2, y: 2 });
    }

    #[test]
    fn an_event_saved_erased_stays_erased_shows_no_page_and_never_starts() {
        // Event 3 is an autorun that adds 1 to V[1]; event 7 is a talk event.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(3, 1, 1, TRIGGER_AUTORUN, vec![add(1, 1)])),
            visible(test_event(
                7,
                5,
                4,
                TRIGGER_ACTION_KEY,
                vec![message("Seven")],
            )),
        ];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let saved = |id, erased| crate::save::SavedEvent {
            id,
            position: (2, 2),
            graphic: String::new(),
            direction: 2,
            erased,
            live: None,
            route_index: None,
        };
        runner.restore_events(&[saved(3, true), saved(7, true)], &events);
        assert!(runner.actors[0].is_erased() && runner.actors[1].is_erased());
        assert_eq!(runner.actors[1].page, None);
        assert!(!runner.solid_event_tiles(&events).contains(&(5, 4)));
        let mut player = Player::new(4, 4);
        player.facing = Direction::Right;
        let idle = held(None, false);
        for _ in 0..4 {
            runner.tick(&mut player, &idle, &events, &world);
        }
        assert_eq!((v(&runner, 1), runner.active_page(&events[0])), (0, None));
        assert_eq!(talk(&mut runner, &mut player, &events, &world), None);
        // A map update refreshes no page for it either.
        runner.update_map(&events);
        assert!(runner.actors[1].is_erased() && runner.active_page(&events[1]).is_none());
    }

    #[test]
    fn an_event_saved_not_erased_runs_as_before() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [visible(test_event(
            3,
            1,
            1,
            TRIGGER_AUTORUN,
            vec![add(1, 1)],
        ))];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        runner.restore_events(
            &[crate::save::SavedEvent {
                id: 3,
                position: (2, 2),
                graphic: String::new(),
                direction: 2,
                erased: false,
                live: None,
                route_index: None,
            }],
            &events,
        );
        assert!(!runner.actors[0].is_erased());
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert!(v(&runner, 1) > 0, "the autorun page ran");
    }

    /// A map with event 10 (half a tile up, at tile (6, 10)) and an autorun
    /// event 11 that runs `transfer` once; returns the runner after one tick.
    fn run_event_transfer(transfer: EventCommand) -> (EventRunner, Vec<WolfMapEvent>) {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let mut chandelier = visible(test_event(10, 6, 10, 0, Vec::new()));
        chandelier.pages[0].flags |= page_options::HALF_TILE_UP;
        let events = vec![
            chandelier,
            visible(test_event(
                11,
                2,
                2,
                TRIGGER_AUTORUN,
                vec![transfer, command(123, &[0])],
            )),
        ];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        (runner, events)
    }

    #[test]
    fn a_transfer_moves_the_map_event_in_half_tiles_and_keeps_its_page_shift() {
        // a v2.x Wolf game's `130 [10, 13, 20, 0, 1]`: the chandelier read at
        // (12, 19) is read and drawn at (13, 19), 16 pixels to the right.
        let before = {
            let mut chandelier = visible(test_event(10, 6, 10, 0, Vec::new()));
            chandelier.pages[0].flags |= page_options::HALF_TILE_UP;
            let mut runner = runner_with(&[]);
            runner.reset_actors(&[chandelier]);
            (
                runner.actors[0].position(),
                runner.actors[0].render_position(16.0),
            )
        };
        assert_eq!(before.0, HalfPoint { x: 12, y: 19 });
        let (runner, _) = run_event_transfer(command(130, &[10, 13, 20, 0, 1]));
        let actor = &runner.actors[0];
        assert_eq!(actor.position(), HalfPoint { x: 13, y: 19 });
        let (x, y) = actor.render_position(16.0);
        assert!((x - before.1.0 - 8.0).abs() < 1e-3, "{x} vs {}", before.1.0);
        assert!((y - before.1.1).abs() < 1e-3);
    }

    #[test]
    fn a_new_map_places_its_events_without_reading_the_previous_maps_actors() {
        // Measured on v200: map 047's event 6 erases itself, then a transfer
        // to map 007, whose event 6 is a half-tile-up clock: it stood at
        // the whole tile on the first visit.
        let mut zombie_trigger = visible(test_event(6, 2, 2, 0, Vec::new()));
        zombie_trigger.pages[0].flags |= page_options::HALF_TILE_UP;
        let mut clock = visible(test_event(6, 6, 10, 0, Vec::new()));
        clock.pages[0].flags |= page_options::HALF_TILE_UP;
        let fresh = {
            let mut runner = runner_with(&[]);
            runner.reset_actors(std::slice::from_ref(&clock));
            (
                runner.actors[0].position(),
                runner.actors[0].render_position(32.0),
            )
        };
        assert_eq!(fresh.0, HalfPoint { x: 12, y: 19 });

        let mut runner = runner_with(&[]);
        runner.reset_actors(&[zombie_trigger]);
        // The erase finished: the old actor shows no page.
        runner.actors[0].restore_erased();
        runner.reset_actors(std::slice::from_ref(&clock));
        assert_eq!(runner.actors[0].position(), fresh.0);
        let (x, y) = runner.actors[0].render_position(32.0);
        assert!((x - fresh.1.0).abs() < 1e-3 && (y - fresh.1.1).abs() < 1e-3);
        assert_eq!(
            runner.actors[0].page,
            Some(0),
            "the new event shows its page"
        );
    }

    /// Event 16 at tile (8, 12) with two pages: page 0 while variable
    /// `2_000_001` is 1, page 1 while it is 2 (`later_flags` added to its
    /// options). With the variable at 0 the event shows no page.
    fn crow(later_flags: u8) -> WolfMapEvent {
        let mut crow = visible(test_event(16, 8, 12, 0, Vec::new()));
        crow.pages.push(crow.pages[0].clone());
        require(&mut crow, 0, 2_000_001, 1);
        require(&mut crow, 1, 2_000_001, 2);
        crow.pages[1].flags |= later_flags;
        crow
    }

    fn set_trigger_variable(runner: &mut EventRunner, value: i32) {
        runner
            .world
            .variables
            .set_int(trigger_scope(1), 2_000_001, value);
    }

    #[test]
    fn a_page_shown_after_the_load_shifts_the_event_half_a_tile() {
        // Measured on v200: map 004's crow (event 16) has no page at load and
        // shows its Half-Tile Up page after the autorun; it was drawn half a
        // tile low until the map reloaded.
        let events = [crow(page_options::HALF_TILE_UP)];
        let mut runner = runner_with(&[]);
        runner.map_id = 1;
        runner.reset_actors(&events);
        assert_eq!(runner.actors[0].page, None);
        let hidden = runner.actors[0].render_position(32.0);

        set_trigger_variable(&mut runner, 2);
        runner.update_map(&events);
        assert_eq!(runner.actors[0].page, Some(1));
        let (x, y) = runner.actors[0].render_position(32.0);
        assert!((x - hidden.0).abs() < 1e-3, "{x} vs {}", hidden.0);
        assert!((y - (hidden.1 - 16.0)).abs() < 1e-3, "{y} vs {}", hidden.1);

        // It stands where a load that showed the page at once puts it.
        let mut loaded = runner_with(&[]);
        loaded.map_id = 1;
        set_trigger_variable(&mut loaded, 2);
        loaded.reset_actors(&events);
        assert_eq!(runner.actors[0].position(), loaded.actors[0].position());
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 16, y: 23 });
    }

    #[test]
    fn a_page_shown_after_the_load_with_the_same_options_changes_nothing() {
        for flags in [0, page_options::HALF_TILE_UP] {
            let mut event = crow(0);
            event.pages[0].flags |= flags;
            event.pages[1].flags |= flags;
            let events = [event];
            let mut runner = runner_with(&[]);
            runner.map_id = 1;
            set_trigger_variable(&mut runner, 1);
            runner.reset_actors(&events);
            let before = (
                runner.actors[0].position(),
                runner.actors[0].render_position(32.0),
            );
            set_trigger_variable(&mut runner, 2);
            runner.update_map(&events);
            assert_eq!(runner.actors[0].page, Some(1));
            assert_eq!(
                (
                    runner.actors[0].position(),
                    runner.actors[0].render_position(32.0)
                ),
                before,
                "flags {flags:#x}"
            );
        }
    }

    #[test]
    fn a_page_shown_later_leaves_an_event_moved_by_command_130_where_it_was_moved() {
        let events = [crow(page_options::HALF_TILE_UP)];
        let mut runner = runner_with(&[]);
        runner.map_id = 1;
        runner.reset_actors(&events);
        runner.actors[0].move_to(HalfPoint { x: 21, y: 30 });
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 21, y: 30 });
        let drawn = runner.actors[0].render_position(32.0);
        set_trigger_variable(&mut runner, 2);
        runner.update_map(&events);
        assert_eq!(runner.actors[0].page, Some(1));
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 21, y: 30 });
        assert_eq!(runner.actors[0].render_position(32.0), drawn);
    }

    #[test]
    fn a_whole_tile_transfer_of_a_map_event_is_doubled() {
        let (runner, _) = run_event_transfer(command(130, &[10, 7, 10, 0, 0]));
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 14, y: 19 });
    }

    #[test]
    fn a_transfer_of_minus_two_moves_the_running_map_event() {
        let (runner, _) = run_event_transfer(command(130, &[-2, 9, 8, 5, 1]));
        assert_eq!(runner.actors[1].position(), HalfPoint { x: 9, y: 8 });
        assert_eq!(
            runner.actors[0].position(),
            HalfPoint { x: 12, y: 19 },
            "the other event stays"
        );
    }

    #[test]
    fn a_map_event_transfer_keeps_the_facing_and_the_animation() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [
            visible(test_event(10, 6, 10, 0, Vec::new())),
            visible(test_event(
                11,
                2,
                2,
                TRIGGER_AUTORUN,
                vec![command(130, &[10, 13, 20, 0, 1]), command(123, &[0])],
            )),
        ];
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        runner.actors[0].body.facing = Direction::Left;
        runner.actors[0].body.cycle_index = 3;
        let mut player = Player::new(4, 4);
        runner.tick(&mut player, &held(None, false), &events, &world);
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 13, y: 20 });
        assert_eq!(runner.actors[0].body.facing, Direction::Left);
        assert_eq!(runner.actors[0].body.cycle_index, 3);
    }

    #[test]
    fn out_of_range_or_unknown_map_event_transfers_are_ignored() {
        for transfer in [
            command(130, &[10, -4, 8, 0, 1]),
            command(130, &[10, 8, -4, 0, 1]),
            command(130, &[10, 500_000, 8, 0, 1]),
            command(130, &[10, 20_000, 20_000, 0, 0]),
            command(130, &[99, 8, 8, 0, 1]),
            command(130, &[-5, 8, 8, 0, 1]),
        ] {
            let (runner, _) = run_event_transfer(transfer);
            assert_eq!(
                runner.actors[0].position(),
                HalfPoint { x: 12, y: 19 },
                "stays"
            );
        }
    }

    #[test]
    fn a_half_tile_event_is_restored_to_its_saved_position() {
        let mut events = [test_event(3, 1, 1, TRIGGER_AUTORUN, Vec::new())];
        events[0].pages[0].flags |= page_options::HALF_TILE_UP | page_options::HALF_TILE_LEFT;
        let mut runner = runner_with(&[]);
        runner.reset_actors(&events);
        // The shifted event stands half a tile up / left of its tile.
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 1, y: 1 });
        runner.restore_events(
            &[crate::save::SavedEvent {
                id: 3,
                position: (5, 7),
                graphic: String::new(),
                direction: 2,
                erased: false,
                live: None,
                route_index: None,
            }],
            &events,
        );
        assert_eq!(runner.actors[0].position(), HalfPoint { x: 5, y: 7 });
    }

    #[test]
    fn a_moving_character_holds_where_it_started_and_where_it_is_going() {
        // Half-tile movement: a character midway between two positions is in
        // the way at both, so a path never routes into its back.
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let events = [test_event(3, 1, 1, 0, Vec::new())];
        let mut runner = runner_with(&[]);
        runner.step_unit = StepUnit::Half;
        runner.reset_actors(&events);
        runner.hero_full_hitbox = true;
        let spots = |runner: &EventRunner, player: &Player| {
            let mut spots: Vec<(bool, HalfPoint)> = runner
                .unit_occupants(&events, None, Some(player))
                .iter()
                .map(|occupant| (occupant.is_hero, occupant.at))
                .collect();
            spots.sort_by_key(|&(hero, at)| (hero, at.x, at.y));
            spots
        };
        let (event_at, hero_at) = (HalfPoint { x: 2, y: 2 }, HalfPoint { x: 4, y: 4 });
        let mut player = Player::new(2, 2);
        assert_eq!(
            spots(&runner, &player),
            [(false, event_at), (true, hero_at)],
            "at rest, one position each"
        );

        // The hero steps a half tile right.
        let right = held(Some(Direction::Right), false);
        runner.tick(&mut player, &right, &events, &world);
        assert!(player.is_moving);
        let hero_to = HalfPoint { x: 5, y: 4 };
        assert_eq!(
            spots(&runner, &player),
            [(false, event_at), (true, hero_at), (true, hero_to)],
        );

        // The event steps a half tile down.
        let tile = &world;
        assert!(runner.actors[0].body.begin_step(Direction::Down, 8, tile));
        let event_to = HalfPoint { x: 2, y: 3 };
        assert_eq!(
            spots(&runner, &player),
            [
                (false, event_at),
                (false, event_to),
                (true, hero_at),
                (true, hero_to)
            ],
        );
    }
}
