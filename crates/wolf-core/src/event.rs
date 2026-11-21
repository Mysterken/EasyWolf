//! Map event pages, start conditions (action key, player touch, autorun,
//! parallel process) and the per-tick driver that runs triggered events,
//! autorun and parallel common events, and locks player movement meanwhile.

use std::sync::Arc;

use wolf_parsers::WolfTileSet;
use wolf_parsers::map::{WolfEventPage, WolfMapEvent, page_options};

use crate::actor::{
    CharacterSettings, EventActor, MoveRoute, RouteContext, RouteHost, RouteTarget, StepAttempt,
};
use crate::audio::{SE_LIST_TYPE, SoundEffect, list_entry};
use crate::character_effect::{CharacterChange, CharacterChangeRequest};
use crate::character_path::{LARGE_BUDGET, Mover as PathMover, Plan, REPLAN};
use crate::collision::{
    CollisionWorld, MapCollision, NoClip, Occupant, UnitOccupants, WithOccupants,
};
use crate::common_event::{CommonEventDef, Trigger};
use crate::compat::CompatProfile;
use crate::contact::{self, EventBody, HalfPoint, StepUnit, UNITS_PER_TILE};
use crate::database::{Databases, DbAddress, DbCell, DbKind, map_loop};
use crate::direction::Direction;
use crate::find_path::{self, Entity};
use crate::follower::FOLLOWER_COUNT;
use crate::input::{
    DirectionRepeat, DirectionState, HeldFrames, InputSnapshot, RepeatSettings, WaitCodes,
};
use crate::interpreter::{
    ChoicePrompt, ControlInput, EventInterpreter, EventWorld, InterpreterSignal,
    MAX_COMMANDS_PER_RESUME, RouteResume, UnsupportedCommand,
};
use crate::key_input::BasicKeyReads;
use crate::map_edit::ChipOverwrite;
use crate::map_info::{CharacterInfo, EventInfo, FollowerPlace, MapGrid};
use crate::message::{ShownMessage, Typewriter};
use crate::native_characters::{LiveEvent, MapEventPages};
use crate::parallel::{
    NO_MAP_EVENT, ParallelCommonEvents, ParallelMapEvents, ParallelPage, RouteStarter,
    trigger_scope,
};
use crate::player::{DEFAULT_SPEED_TABLE, Player};
use crate::random::SharedRandom;
use crate::save::SavedEvent;
use crate::screen::{CameraSpace, follow_camera_zoomed};
use crate::system_info::{
    DEFAULT_KEY_CONFIG_KEYBOARD, NO_CHOICE_CURSOR, SYSTEM_CHOICE_CURSOR, SYSTEM_FOLLOWER_SPACING,
    SYSTEM_KEY_CONFIG_KEYBOARD_CODES, SYSTEM_MESSAGE_SHOWING, SYSTEM_MOUSE_X, SYSTEM_MOUSE_Y,
    SYSTEM_PICTURE_TEXT_SPEED, SYSTEM_SCREEN_HEIGHT, SYSTEM_SCREEN_WIDTH,
};
use crate::variables::{
    CommonSelves, Comparison, EventScope, HeroFields, HeroWrite, SYSTEM_HERO_MOVING, VarRef,
    VariableStore,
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

/// The farthest half-tile position (per axis) command 130 may put a map
/// event at; a safety bound, far beyond any map, not a Game.exe limit.
#[allow(
    clippy::as_conversions,
    reason = "a const initializer cannot call `From`, and `i16::MAX` widens losslessly to `i32`"
)]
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
    page.condition_operators
        .into_iter()
        .zip(page.condition_variables)
        .zip(page.condition_values)
        .all(|((operator, variable), value)| {
            if operator & CONDITION_ENABLED_MASK == 0 {
                return true;
            }
            let Some(comparison) = Comparison::from_code(i32::from(operator >> 4)) else {
                return false;
            };
            let variable = if PAGE_SELF_VARIABLE_ALIASES.contains(&variable) {
                variable.wrapping_add(PAGE_SELF_VARIABLE_OFFSET)
            } else {
                variable
            };
            comparison.holds(vars.get_int(scope, variable), value)
        })
}

/// Index of the page `event` shows on map `map_id`: the highest whose start
/// conditions all hold, or `None` (the event is hidden and inert).
pub fn active_page_index(event: &WolfMapEvent, vars: &VariableStore, map_id: u32) -> Option<usize> {
    let scope = EventScope {
        map_id,
        event_id: event.id,
    };
    event
        .pages
        .iter()
        .enumerate()
        .rev()
        .find(|(_, page)| page_conditions_hold(page, vars, scope))
        .map(|(index, _)| index)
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

/// What the map-information fields read about one map event: its place, look and trigger.
fn event_character_info(
    actor: &EventActor,
    event: &WolfMapEvent,
    collision: &MapCollision<'_>,
    tile_size: i32,
    tile_px: f32,
) -> CharacterInfo {
    let page = actor.page.and_then(|i| event.pages.get(i));
    let position = actor.position();
    CharacterInfo {
        position,
        quarter_pixel: quarter_pixels(actor.render_position(tile_px)),
        direction: numpad_digit(actor.body.facing),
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
        move_speed: actor.move_speed,
        shadow: page.map_or(0, |p| shadow_number(p.shadow_graphic)),
        tile_tag: i32::from(collision.tile_tag(position.x, position.y)),
        solid: page.is_some_and(|p| actor.is_solid(p)) && !actor.is_erased(),
    }
}

/// Applies the `overwrites` command 242 made this tick to `grid`, a snapshot
/// of the host's map, which only takes them at the end of the tick.
fn replay_overwrites(grid: &mut Arc<MapGrid>, overwrites: &[ChipOverwrite]) {
    if !overwrites.is_empty() {
        let grid = Arc::make_mut(grid);
        for overwrite in overwrites {
            grid.apply_overwrite(overwrite);
        }
    }
}

/// A drawn position in pixels as Game.exe keeps it, in quarter pixels
/// (rounded to the nearest).
fn quarter_pixels((x, y): (f32, f32)) -> (i32, i32) {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::as_conversions,
        reason = "a float to int `as` saturates, which is the intended clamp of an absurd position"
    )]
    let quarter = |pixels: f32| (pixels * 4.0).round() as i32;
    (quarter(x), quarter(y))
}

/// The numpad digit of `direction` (its discriminant: 2 down, 4 left, 6 right, 8 up, ...).
fn numpad_digit(direction: Direction) -> u8 {
    #[allow(
        clippy::as_conversions,
        reason = "`Direction` is `repr(u8)` and its discriminants are the numpad digits"
    )]
    let digit = direction as u8;
    digit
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
///   of it, or past a counter (see `Self::mark_action_events`);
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
    /// The event interpreter that runs command lists.
    pub interpreter: EventInterpreter,
    /// The map characters and tile state the interpreter acts on.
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
    /// Whether the current map wraps on its x / y axis, set from the map's loop
    /// setting by [`Self::refresh_map_loop`] whenever the host loads a map.
    pub map_loop: (bool, bool),
    /// The editor-era capability table of `Game.dat` ([`crate::SystemInfo::compat`]), set by the
    /// host ([`Self::set_system_compat`]); the historical gates read it. Latest unless changed.
    pub compat: CompatProfile,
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
    /// The stand-in world [`EventRunner::with_route_starter`] leaves in the runner while the
    /// real one is out: an [`EventWorld`] holds a random generator that a default one allocates,
    /// so one is made on the first call and kept.
    world: Option<EventWorld>,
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
            compat: CompatProfile::latest(),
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
    /// Creates a runner with no map loaded and nothing running.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the editor-era capability table of the game's `Game.dat` ([`Self::compat`]), the
    /// one entry point the host uses when it loads a game.
    pub fn set_system_compat(&mut self, system: &crate::SystemInfo) {
        self.compat = system.compat;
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

    /// The message shown by the running event, if any: the main event's, else a parallel event's.
    pub fn message(&self) -> Option<&str> {
        self.shown_message().map(|message| message.text.as_str())
    }

    /// [`Self::message`] with its expanded lines, for the message window.
    ///
    /// There is one message window, whichever event opened it: a parallel map event's or common
    /// event's message is shown, and holds the hero, while the main event shows none (the main
    /// event's takes the window first).
    pub fn shown_message(&self) -> Option<&ShownMessage> {
        self.interpreter
            .shown_message()
            .or_else(|| self.parallel_message())
    }

    /// The message a parallel event shows: a map event's, else a common event's.
    fn parallel_message(&self) -> Option<&ShownMessage> {
        self.parallel_events
            .shown_message()
            .or_else(|| self.parallel.shown_message())
    }

    /// The open choice prompt the choice window shows: the main event's, else a parallel map
    /// event's, else a parallel common event's. The window is the game's one (Game.exe has one
    /// choice window whichever interpreter opens it), and a parallel event that asks (the v2
    /// game's game-over screen, a common event a parallel map event calls) answers to the keys on
    /// its own ([`EventInterpreter::resume`]); only the drawing needs it named.
    pub fn shown_choices(&self) -> Option<&ChoicePrompt> {
        self.interpreter
            .choices()
            .or_else(|| self.parallel_events.choosing()?.choices())
            .or_else(|| self.parallel.choosing()?.choices())
    }

    /// Puts the cursor of the prompt [`Self::shown_choices`] names on option `option`, without a
    /// sound (a host's own pointing at a row). False without a prompt or such an option.
    pub fn set_choice_cursor(&mut self, option: usize) -> bool {
        if self.interpreter.choices().is_some() {
            return self.interpreter.set_choice_cursor(option);
        }
        if let Some(run) = self.parallel_events.choosing_mut() {
            return run.set_choice_cursor(option);
        }
        self.parallel
            .choosing_mut()
            .is_some_and(|run| run.set_choice_cursor(option))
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
    /// Ver 3.692 ([`CompatProfile::erase_halts_move_route`]) the erase also stops the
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
                if self.compat.erase_halts_move_route {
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
    fn sync_actors(&mut self, events: &[WolfMapEvent]) {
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
            if let Some(speed) = saved.move_speed {
                actor.move_speed = speed;
            }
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
    ///
    /// `grid` is [`Self::map_grid`]'s for `collision`: a tick checks it once, as neither the
    /// map nor the tileset `collision` borrows can change while the tick runs.
    #[allow(clippy::too_many_lines)]
    fn refresh_map_info(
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
            move_speed: self.hero.move_speed,
            shadow: 0,
            tile_tag: i32::from(collision.tile_tag(hero_position.x, hero_position.y)),
            solid: false,
        };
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
        let characters = self.actors.len().min(events.len());
        info.graphics.resize_with(characters, String::new);
        for ((graphic, actor), event) in info.graphics.iter_mut().zip(&self.actors).zip(events) {
            let name = actor.sprite.as_deref().unwrap_or_else(|| {
                actor
                    .page
                    .and_then(|i| event.pages.get(i))
                    .map_or("", |page| {
                        if page.graphic_tile_id >= 0 {
                            ""
                        } else {
                            page.graphic_name.as_str()
                        }
                    })
            });
            graphic.clear();
            graphic.push_str(name);
        }
        info.events.clear();
        info.events
            .extend(self.actors.iter().zip(events).map(|(actor, event)| {
                event_character_info(actor, event, collision, tile_size, tile_px)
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
        // Overwrites made earlier in this tick (by the map events) are not in
        // the host's map yet: they stay visible to the commands that follow.
        replay_overwrites(&mut info.grid, &self.world.map_chip_overwrites);
        info.hero_full_hitbox = self.hero_full_hitbox;
        info.map_loop = self.map_loop;
        info.compat = self.compat;
        // The events' own character variables (`9190000 + f`, `9100000 + 10 * e + f`) read the
        // same positions: a common event measuring its caller's distance to the hero needs them.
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
                pixel: (0, 0),
                shadow: actor
                    .page
                    .and_then(|i| event.pages.get(i))
                    .map_or(0, |p| i32::from(p.shadow_graphic)),
            };
            (event.id, fields)
        }));
    }

    /// Starts the passability flags of command 240 from `collision`'s tileset
    /// when the runner holds none for it (the host rebases them whenever it
    /// loads a tileset), and gives the command the game's version.
    fn sync_tile_passability(&mut self, collision: &MapCollision<'_>) {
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
    fn live_tileset(&self, collision: &MapCollision<'_>) -> Option<WolfTileSet> {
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
    fn map_grid(&mut self, collision: &MapCollision<'_>) -> Arc<MapGrid> {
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
        );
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
        player.step_units = self.hero.effective_step_units(self.step_unit);
        player.set_follower_spacing(self.world.variables.system_var(SYSTEM_FOLLOWER_SPACING));
        player.full_hitbox = self.hero_full_hitbox;
        for actor in &mut self.actors {
            actor.body.step_units = actor.effective_step_units(self.step_unit);
            actor.body.full_hitbox = actor.has_option(page_options::HITBOX_1X1);
        }
    }

    /// Map event `index` as the path search's obstacle table holds it.
    fn path_entity(&self, index: usize, event: &WolfMapEvent) -> Entity {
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
        let Some(event) = events.get(index) else {
            return Vec::new();
        };
        find_path::footprint(&self.path_entity(index, event)).collect()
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
        entities.extend(
            events
                .iter()
                .enumerate()
                .map(|(index, event)| self.path_entity(index, event)),
        );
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
        if self.step_unit == StepUnit::Half || actor.body.step_units.is_some() {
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
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        control: &ControlInput,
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
            if let Some(actor) = self.actors.get_mut(index) {
                actor.step_erase();
                self.move_actor(index, player, events, map, autonomous, None);
                if let Some(actor) = self.actors.get_mut(index) {
                    actor.body.tick_walking_pose();
                    actor.effects.tick();
                    let at = actor.position();
                    self.mark_if_touching(events, map, player, index, at);
                }
            }
            if let Some(&(_, page_index)) = shown.iter().find(|(id, _)| *id == event.id)
                && self.may_start(index)
                && let Some(page) = event.pages.get(page_index)
                && let Some(signal) = self.run_parallel_page(
                    &ParallelPage {
                        event_id: event.id,
                        page: page_index,
                        commands: &page.commands,
                    },
                    control,
                    player,
                    events,
                    map,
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

    /// One frame of a parallel map event's `page` ([`ParallelMapEvents::run_page_routes`]), its
    /// command 201 routes starting as the command runs.
    fn run_parallel_page(
        &mut self,
        page: &ParallelPage<'_>,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let map_id = self.map_id;
        let mut parallel_events = std::mem::take(&mut self.parallel_events);
        let signal = self.with_route_starter(player, events, map, |world, starter| {
            parallel_events.run_page_routes(page, control, world, map_id, Some(starter))
        });
        self.parallel_events = parallel_events;
        signal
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
    ///    parallel page (`Self::update_map_events`);
    /// 2. the hero's movement half (`Self::move_hero`),
    ///    then its flash and shake;
    /// 3. the main event (`Self::run_main_event`); an open
    ///    message or choice window holds it without seeing the presses;
    /// 4. the parallel common events (list; each
    ///    sees the tick's presses);
    /// 5. routes events gave (command 201) start, then the hero's input half
    ///    (`Self::steer_hero`), then the choice and
    ///    message windows take the tick's press:
    ///    the press that closes a window never reaches the action key;
    /// 6. pictures advance ([`crate::picture::Pictures::tick`]), so a move
    ///    started this tick takes its first step this tick; then the screen
    ///    tone and flash; then the transition of
    ///    command 162 counts down.
    #[allow(
        clippy::too_many_lines,
        reason = "one linear sequence of the frame's phases in Game.exe's order, with a comment at each"
    )]
    pub fn tick(
        &mut self,
        player: &mut Player,
        input: &InputSnapshot,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        // Basic keys command 125 simulated last tick are held for this one, then cleared
        // (Game.exe's `Input::update` ORs them into the held state).
        let simulated = std::mem::take(&mut self.world.simulated_basic_keys);
        let held = |mask: u8| simulated & mask != 0;
        // The rebindable Confirm / Cancel / Sub keys (system variables 52..=54, `100 + DIK_*`).
        let bound = |slot: u32, default: i32| {
            let code = self
                .world
                .variables
                .system
                .get(&slot)
                .copied()
                .unwrap_or(default);
            SYSTEM_KEY_CONFIG_KEYBOARD_CODES.contains(&code)
                && u8::try_from(code.saturating_sub(100)).is_ok_and(|dik| input.keys.is_held(dik))
        };
        let [confirm_key, cancel_key, sub_key] = DEFAULT_KEY_CONFIG_KEYBOARD;
        let injected = InputSnapshot {
            action: input.action || held(0x01) || bound(52, confirm_key),
            cancel: input.cancel || held(0x02) || bound(53, cancel_key),
            sub: input.sub || held(0x04) || bound(54, sub_key),
            down: input.down || held(0x10),
            left: input.left || held(0x20),
            right: input.right || held(0x40),
            up: input.up || held(0x80),
            ..*input
        };
        let input = &injected;
        self.world.screen_scroll.begin_frame();
        // What the message window's open flag is when its update starts: a message opened this
        // tick by the main event only opens in that update, after the flag is sampled.
        let message_open_at_start = self.shown_message().is_some();
        // Game.exe zeroes its command counter (system variable 108) here.
        self.world.variables.frame_commands = 0;
        self.world.basic_key_reads = BasicKeyReads::default();
        self.world.mouse_polled = false;
        self.sync_tile_passability(collision);
        // A host that did not copy the last tick's command 240 into its tileset collides with it.
        let live_tileset = self.live_tileset(collision);
        let live_collision = live_tileset
            .as_ref()
            .map(|tileset| MapCollision::new(collision.map, tileset));
        let collision = live_collision.as_ref().unwrap_or(collision);
        self.sync_actors(events);
        self.sync_hero_variables(player);
        self.sync_mouse_variables(input);
        self.apply_step_units(player);
        let grid = self.map_grid(collision);
        self.refresh_map_info(player, events, collision, Arc::clone(&grid));
        self.world.pictures.set_camera(self.world.variables.camera);
        self.world
            .pictures
            .set_keep_erased_effects(!self.compat.erase_resets_effects);
        self.world
            .pictures
            .set_hover_includes_far_edges(!self.compat.picture_hover_excludes_far_edges);
        let repeat = RepeatSettings::from_system(
            |n| self.world.variables.system_var(n),
            self.world.frame_step,
        );
        // An old game's Game.exe releases the keys command 126 disabled for key input
        // before anything reads them, so a press made meanwhile never reaches the
        // message window or a key wait, and the press edge comes when the key is back.
        let keys_in = if self.world.basic_keys_follow_key_input {
            self.world.key_permissions.key_input.filter_buttons(*input)
        } else {
            *input
        };
        let control = self.keys.advance(&keys_in, &repeat);
        // What the parallel interpreters read: the same keys, and the tap walk's step as held.
        // The hero, the windows and the main event keep `control`.
        let read_control = self
            .read_keys
            .advance(&self.with_walk_key(keys_in), &repeat);
        // A parallel runner with an open prompt resumes without presses (its message window
        // takes the answer after the hero's input, like the main event's); the runners
        // strip them per run, so a sibling waiting on a press still sees the edge.
        let map_prompt = self.parallel_events.has_prompt();
        let common_prompt = self.parallel.has_prompt();
        // The main event's open prompt: it takes its answer after the hero's input.
        let prompt_open = self.interpreter.has_prompt();
        let scope = trigger_scope(self.map_id);
        self.publish_event_active(scope);
        self.world.screen_shake.tick();
        self.world.map_zoom.tick();
        self.world.screen_scroll.tick();
        let map_parallel = self.update_map_events(player, events, collision, &read_control);
        let steering = self.hero_direction(&control);
        self.move_hero(player, steering, events, collision);
        // The main event and the parallel events read the hero as this tick's movement left it.
        self.sync_hero_variables(player);
        self.refresh_map_info(player, events, collision, grid);
        let mut running = std::mem::take(&mut self.world.routes_running);
        self.routes_running_into(events, &mut running);
        self.world.routes_running = running;
        // An open message or choice window takes its answer after the
        // hero's input, not here.
        let spent;
        let main_control = if prompt_open {
            spent = control.without_presses();
            &spent
        } else {
            &control
        };
        self.apply_close_message();
        let signal = self.run_main_event(main_control, player, events, collision);
        // A command 240 the main event ran changes what the rest of the tick collides with.
        let live_tileset = self.live_tileset(collision);
        let live_collision = live_tileset
            .as_ref()
            .map(|tileset| MapCollision::new(collision.map, tileset));
        let collision = live_collision.as_ref().unwrap_or(collision);
        // Game.exe reads system variable 13 from the main event's state when a command asks, so
        // the interpreters after the main event's step see the event it just started or ended.
        self.publish_event_active(scope);
        if !self.world.message_showing_is_sampled {
            self.update_message_showing();
        }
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
            let map_id = self.map_id;
            let mut parallel = std::mem::take(&mut self.parallel);
            let signal = self.with_route_starter(player, events, collision, |world, starter| {
                parallel.tick_routes(&read_control, world, map_id, Some(starter))
            });
            self.parallel = parallel;
            signal
        };
        // A common event's parallel interpreter loaded a game (the game over event's Retry):
        // the rest of the execution state goes like after the main event's load.
        if matches!(common_parallel, Some(InterpreterSignal::GameLoaded { .. })) {
            self.purge_execution_state();
        }
        // ... or one a common event's parallel interpreter ran.
        let live_tileset = self.live_tileset(collision);
        let live_collision = live_tileset
            .as_ref()
            .map(|tileset| MapCollision::new(collision.map, tileset));
        let collision = live_collision.as_ref().unwrap_or(collision);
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
        let busy = self.main_event_pending(events) || self.parallel_message().is_some();
        self.steer_hero(player, busy, &control, events, collision);
        // The choice and message windows close on
        // the press after the hero's input: the closing press never reaches
        // the action-key check, and the event goes on next tick.
        if prompt_open {
            self.interpreter.answer_prompt(&control, &self.world);
        }
        if map_prompt {
            self.parallel_events.answer_prompt(&control, &self.world);
        }
        if common_prompt {
            self.parallel.answer_prompt(&control, &self.world);
        }
        let mut running = std::mem::take(&mut self.world.routes_running);
        self.routes_running_into(events, &mut running);
        self.world.routes_running = running;
        if self.world.message_showing_is_sampled {
            self.write_message_showing(message_open_at_start);
        } else {
            self.update_message_showing();
        }
        // The choice window's cursor row, or -1 without one.
        let cursor = self.shown_choices().map_or(NO_CHOICE_CURSOR, |prompt| {
            i32::try_from(prompt.cursor).unwrap_or(i32::MAX)
        });
        self.world
            .variables
            .system
            .insert(SYSTEM_CHOICE_CURSOR, cursor);
        let frame_step = self.world.frame_step.max(1);
        // A delayed text picture takes system variable 11 as its delay ends.
        self.world.pictures.set_text_typewriter(Typewriter {
            speed: self.world.variables.system_var(SYSTEM_PICTURE_TEXT_SPEED),
            encoding: self.world.text_encoding,
            frame_step,
            open_delay: 0,
        });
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

    /// Sets the sheet settings of the characters (the host reads them from the system settings)
    /// and brings the hero's pattern count and standing column to them.
    pub fn set_character_settings(&mut self, settings: CharacterSettings) {
        self.character_settings = settings;
        self.sync_hero_pattern();
    }

    /// Puts the hero on the neutral column of a sheet with the configured pattern count (column
    /// 1 of 3 patterns, column 2 of 5), and keeps [`EventActor::body`]'s pattern count at it.
    pub fn sync_hero_pattern(&mut self) {
        let count = self.character_settings.pattern_count;
        self.hero.body.pattern_count = count;
        self.hero.pattern = crate::animation::neutral_column(count);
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
        self.sync_hero_pattern();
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
    /// Stores whether the main event runs as system variable 13 ([`SYSTEM_EVENT_ACTIVE`]).
    fn publish_event_active(&mut self, scope: EventScope) {
        let active = i32::from(self.interpreter.is_running());
        self.world
            .variables
            .set_int(scope, SYSTEM_EVENT_ACTIVE, active);
    }

    fn update_message_showing(&mut self) {
        let showing = self.shown_message().is_some();
        self.write_message_showing(showing);
    }

    fn write_message_showing(&mut self, showing: bool) {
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
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let first = self.interpreter.executed();
        let mut signal = if self.interpreter.is_running() {
            let scope = self.interpreter.scope();
            let signal = self.resume_main_event(control, player, events, map);
            self.end_main_event(scope, events);
            signal
        } else {
            None
        };
        while !self.interpreter.is_running()
            && !takes_the_host(signal.as_ref())
            && self.interpreter.executed().saturating_sub(first) < self.frame_command_limit
        {
            let Some(started) = self.start_next(control, player, events, map) else {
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
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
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
            let event = Arc::clone(self.world.common_events.get(id)?);
            self.interpreter
                .start_common(trigger_scope(self.map_id), &event);
            return Some(self.resume_main_event(control, player, events, map));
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
            let signal = self.start(event, control, player, events, map);
            self.end_main_event(Some(scope), events);
            return Some(signal);
        }
        self.start_autorun(control, player, events, map)
    }

    /// [`EventInterpreter::resume`] for the main event, with each command 201 starting its
    /// route before the next command runs (Game.exe's setter runs the route's first pass before
    /// it returns): the interpreter ends its call after the command, the routes start
    /// ([`Self::start_routes_now`]) and the call goes on.
    fn resume_main_event(
        &mut self,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        // A loop of 201s must still end the tick: past the limit the rest queues as before.
        for _ in 0..MAX_COMMANDS_PER_RESUME {
            match self.interpreter.resume_to_route(control, &mut self.world) {
                RouteResume::Done(signal) => return signal,
                RouteResume::RouteStarted => self.start_routes_now(player, events, map),
            }
        }
        self.interpreter.resume(control, &mut self.world)
    }

    /// Starts the routes command 201 queued ([`Self::start_move_routes`]) and refreshes the list
    /// of the characters running one, which the 201 and 202 waits that follow read.
    fn start_routes_now(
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
    fn with_route_starter<R>(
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

    /// The marks command 211 asked for: each named map event that shows a
    /// page (a page's command list always holds Game.exe's end marker) and
    /// is not being erased is marked to start.
    fn apply_start_requests(&mut self, events: &[WolfMapEvent]) {
        for id in std::mem::take(&mut self.world.start_requests) {
            if let Some((index, event)) =
                events.iter().enumerate().find(|(_, event)| event.id == id)
                && self.active_page_at(index, event).is_some()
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
        self.sync_hero_animation(player);
        let (was_moving, from) = (player.is_moving, player.position());
        // A step the hero committed on the tick it arrived, which a released key (or a key no
        // longer allowed) leaves unsteered, is taken back before it runs a tick.
        player.begin_tick(self.hero.has_forced_route() || steering.is_some());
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
    fn hero_direction(&self, control: &ControlInput) -> Option<Direction> {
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
    /// `Self::mark_action_events`, which marks exactly these). Does not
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
        let Some(actor) = self.actors.get(index) else {
            return;
        };
        let page = events
            .get(index)
            .and_then(|event| self.active_page_at(index, event));
        // A forced route belongs to the character, not to its page:
        // an event showing none still steps it. Everything else about a
        // pageless event stands still.
        if page.is_none() && start.is_none() && !actor.has_forced_route() {
            return;
        }
        // An actor the tick leaves where it is, or whose move timer has not
        // run out, reads no obstacles: skip building the tables of them.
        let frame_step = self.world.frame_step;
        if start.is_none() && !actor.needs_route_world(page, autonomous, frame_step) {
            if let Some(actor) = self.actors.get_mut(index) {
                actor.tick_without_world(page, autonomous, frame_step);
            }
            return;
        }
        let leader = (player.tile_x, player.tile_y);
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
        // A graphic written to a character variable (command 122) changes the image like
        // command 290's graphic change.
        for (target, name) in self.world.variables.take_graphic_writes() {
            self.world.character_changes.push(CharacterChangeRequest {
                target,
                change: CharacterChange::Graphic(name),
            });
        }
        for request in std::mem::take(&mut self.world.character_changes) {
            if let RouteTarget::Follower(k) = request.target {
                // A graphic is the party slot's sprite (as with route
                // command 44).
                if let CharacterChange::Graphic(name) = &request.change {
                    if let Ok(position) = i32::try_from(k.saturating_add(2)) {
                        self.world.party.set(position, name);
                    }
                    continue;
                }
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
                    self.sync_hero_animation(player);
                }
                Some(index) => {
                    let Some(actor) = self.actors.get_mut(index) else {
                        continue;
                    };
                    change_settings(actor, &request.change);
                    change_body(&mut actor.body, &request.change);
                }
            }
        }
        self.sync_hero_variables(player);
    }

    /// Keeps the player's walk cycle switch ([`Player::walk_animation`]) equal to the hero's
    /// "Walk Animation" option (route commands 34 and 35, command 290): turned off, a cycle under
    /// way goes back to the neutral pattern at once.
    fn sync_hero_animation(&self, player: &mut Player) {
        let on = self.hero.has_option(page_options::WALK_ANIMATION);
        if player.walk_animation && !on {
            player.cycle_index = 0;
            player.accumulator = 0.0;
        }
        player.walk_animation = on;
        // The sheet kind decides how a diagonal step faces ([`Player::diagonal_sprites`]).
        player.diagonal_sprites = self.character_settings.diagonal_sprites;
    }

    /// Shows the player's fields to the character variables
    /// (`9180000..=9180009`).
    fn sync_hero_variables(&mut self, player: &Player) {
        // The position fields read the target the hero is stepping or sliding to, as Game.exe
        // moves the position when a step starts; the drawn position follows it.
        let drawn = player.position();
        let target = Self::hero_position(player);
        self.world.variables.hero = HeroFields {
            tile: (
                target.x.div_euclid(UNITS_PER_TILE),
                target.y.div_euclid(UNITS_PER_TILE),
            ),
            position: (target.x, target.y),
            height: self.hero.height,
            drawn_position: (drawn.x, drawn.y),
            facing: i32::from(numpad_digit(player.facing)),
            pixel: player.pixel,
            shadow: 0,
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
    /// the facing, the height, the pixel offset set as it is (not moved to,
    /// as command 290's pixel movement does), and the position, which the
    /// hero slides to ([`Player::slide_to`]) once every write is read.
    fn apply_hero_writes(&mut self, player: &mut Player) {
        let mut slide_target: Option<HalfPoint> = None;
        for write in self.world.variables.take_hero_writes() {
            match write {
                HeroWrite::Facing(facing) => player.facing = facing,
                HeroWrite::PixelX(x) => player.pixel.0 = x,
                HeroWrite::PixelY(y) => player.pixel.1 = y,
                HeroWrite::HalfX(x) => {
                    slide_target
                        .get_or_insert_with(|| Self::hero_position(player))
                        .x = x;
                }
                HeroWrite::HalfY(y) => {
                    slide_target
                        .get_or_insert_with(|| Self::hero_position(player))
                        .y = y;
                }
                HeroWrite::Height(height) => self.hero.height = height,
            }
        }
        if let Some(to) = slide_target {
            player.slide_to(to);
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
    fn tick_followers(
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
    fn step_follower(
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
    fn start_autorun(
        &mut self,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<Option<InterpreterSignal>> {
        let event = self.autorun_common_event()?.clone();
        self.interpreter
            .start_common(trigger_scope(self.map_id), &event);
        Some(self.resume_main_event(control, player, events, map))
    }

    /// The first autorun common event (by ID) whose condition holds.
    fn autorun_common_event(&self) -> Option<&Arc<CommonEventDef>> {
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
    fn start(
        &mut self,
        event: &WolfMapEvent,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let commands = self
            .active_page(event)
            .map_or(&[][..], |page| &page.commands);
        let scope = EventScope {
            map_id: self.map_id,
            event_id: event.id,
        };
        self.interpreter.start(scope, commands);
        self.resume_main_event(control, player, events, map)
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
mod tests;
