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
use crate::character_shadow::shadow_info_value;
use crate::collision::{
    CollisionWorld, MapCollision, NoClip, Occupant, UnitOccupants, WithOccupants,
};
use crate::command_list::CommandList;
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
    AnomalyCounters, ChoicePrompt, ControlInput, EventInterpreter, EventWorld, InterpreterSignal,
    MAX_COMMANDS_PER_RESUME, RouteResume, UnsupportedCommand,
};
use crate::key_input::BasicKeyReads;
use crate::map_edit::ChipOverwrite;
use crate::map_info::{CharacterInfo, DrawnSheet, EventInfo, FollowerPlace, MapGrid};
use crate::message::{ShownMessage, Typewriter};
use crate::native_characters::{LiveEvent, MapEventPages};
use crate::parallel::{
    NO_MAP_EVENT, ParallelCommonEvents, ParallelMapEvents, ParallelPage, RouteStarter,
    trigger_scope,
};
use crate::player::{DEFAULT_SPEED_TABLE, Player};
use crate::random::SharedRandom;
use crate::save::SavedEvent;
use crate::screen::{CameraSpace, ScrollSpace, follow_camera_zoomed};
use crate::system_info::{
    DEFAULT_KEY_CONFIG_KEYBOARD, DEFAULT_KEY_CONFIG_PAD, NO_CHOICE_CURSOR, SYSTEM_CHOICE_CURSOR,
    SYSTEM_FOLLOWER_SPACING, SYSTEM_KEY_CONFIG_KEYBOARD_CODES, SYSTEM_KEY_CONFIG_PAD,
    SYSTEM_KEY_CONFIG_PAD_CODES, SYSTEM_MESSAGE_SHOWING, SYSTEM_MOUSE_X, SYSTEM_MOUSE_Y,
    SYSTEM_NEXT_PICTURE_NEAREST, SYSTEM_PICTURE_TEXT_SPEED,
};
use crate::variables::{
    CommonSelves, Comparison, EventCharWrite, EventFieldWrite, EventScope, HeroFields, HeroWrite,
    SYSTEM_HERO_MOVING, VarRef, VariableStore,
};

mod between;
mod main_event;
mod map;
mod occupancy;
mod routes;
mod tick;
mod triggers;
use self::routes::*;
mod characters;
mod movement;
mod persist;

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
pub(crate) const MAX_EVENT_TRANSFER_UNITS: i32 = i16::MAX as i32;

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
    conditions_hold(
        page.condition_operators,
        page.condition_variables,
        page.condition_values,
        vars,
        scope,
    )
}

/// [`page_conditions_hold`] over the three condition arrays of a page.
fn conditions_hold(
    operators: [u8; 4],
    variables: [i32; 4],
    values: [i32; 4],
    vars: &VariableStore,
    scope: EventScope,
) -> bool {
    operators
        .into_iter()
        .zip(variables)
        .zip(values)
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

/// Index of the page of the recorded `event` that shows on map `map_id`: the highest whose
/// start conditions all hold, or `None` (the event is hidden and inert).
pub fn active_record_page_index(
    event: &crate::native_characters::EventRecord,
    vars: &VariableStore,
    map_id: u32,
) -> Option<usize> {
    let scope = EventScope {
        map_id,
        event_id: event.id,
    };
    event.pages.iter().rposition(|page| {
        let c = &page.conditions;
        conditions_hold(c.operators, c.variables, c.values, vars, scope)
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

/// What the map-information fields read about one map event: its place, look and trigger.
fn event_character_info(
    actor: &EventActor,
    event: &WolfMapEvent,
    collision: &MapCollision<'_>,
    (tile_size, tile_px): (i32, f32),
    eight_directions: bool,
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
        motion: actor.body.motion,
        move_speed: actor.move_speed,
        shadow: page.map_or(0, |_| shadow_info_value(actor.shadow)),
        tile_tag: i32::from(collision.tile_tag(position.x, position.y)),
        solid: page.is_some_and(|p| actor.is_solid(p)) && !actor.is_erased(),
        shake: actor.effects.offset(),
        opacity: actor.opacity,
        opacity_offset: actor.effects.opacity_offset(),
        sheet: match page {
            Some(p) if !actor.sprite_name(p).is_empty() => DrawnSheet::Sheet {
                patterns: actor.body.pattern_count,
                eight_directions,
            },
            Some(p) if p.graphic_tile_id >= 0 => DrawnSheet::Chip,
            _ => DrawnSheet::None,
        },
        full_hitbox: actor.has_option(page_options::HITBOX_1X1),
        direction_fixed: actor.has_option(page_options::FIXED_DIRECTION),
        above_characters: actor.has_option(page_options::ABOVE_CHARACTERS),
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

/// Whether the main event's `signal` moves the hero to another place (a
/// transfer, a loaded save) or ends the game (command 175): it wins
/// over the background events' signals and ends the chaining of events.
fn takes_the_host(signal: Option<&InterpreterSignal>) -> bool {
    matches!(
        signal,
        Some(
            InterpreterSignal::MapTransfer { .. }
                | InterpreterSignal::GameLoaded { .. }
                | InterpreterSignal::ExitGame
                | InterpreterSignal::ReturnToTitle
                | InterpreterSignal::RestartGame { .. }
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
    /// Whether letting go of a direction stops the hero on the tile it just
    /// arrived on, taking back the next step before it runs. For on-screen
    /// controls, whose release lags the arrival; a host sets it each tick.
    /// Game.exe keeps that step, and so does the default, `false`.
    pub walk_release_stops: bool,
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
    /// Start marks (as the original keeps them), one per map event in map order:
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
            follower_actors: std::array::from_fn(|_| EventActor::follower()),
            hero_full_hitbox: false,
            character_settings: CharacterSettings::default(),
            step_unit: StepUnit::Whole,
            walk_release_stops: false,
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
            .shown_choices()
            .or_else(|| self.parallel_events.choosing()?.shown_choices())
            .or_else(|| self.parallel.choosing()?.shown_choices())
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

    /// The behavior anomalies counted since the last call, summed over the main
    /// event and the parallel map and common events.
    pub fn take_anomalies(&mut self) -> AnomalyCounters {
        let mut all = self.interpreter.take_anomalies();
        all.merge(&self.parallel_events.take_anomalies());
        all.merge(&self.parallel.take_anomalies());
        all
    }

    /// The page `event` currently shows, if any.
    pub fn active_page<'e>(&self, event: &'e WolfMapEvent) -> Option<&'e WolfEventPage> {
        event.pages.get(self.shown_page_index(event)?)
    }

    /// Index of the page `event` shows: the highest whose conditions hold
    /// ([`active_page_index`]), except for an event command 173 reached
    /// One being erased keeps the page it showed (adjusted version
    /// 323 or more: no page switch while it is being erased), an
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

    /// The actor of the map's event `index` (`event`): the actor at the same
    /// index (they are placed one per event, in order) when it is the
    /// event's, else the search by ID.
    #[must_use]
    pub fn actor_at(&self, index: usize, event: &WolfMapEvent) -> Option<&EventActor> {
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

    /// Leaves every interpreter idle after a game load (command 220): the
    /// main event's call stack, the parallel common events' runs and the
    /// parallel map events' runs, and the start marks and reservations
    /// (commands 210 / 211). A saved game never resumes mid-command or
    /// mid-subroutine, and a parallel event's run is not part of it.
    pub fn purge_execution_state(&mut self) {
        self.interpreter.purge();
        self.world.abort_main_event = false;
        self.parallel.purge();
        self.parallel_events.purge();
        self.marks.fill(false);
        self.world.reserved_common_event = None;
        self.world.start_requests.clear();
    }

    /// Makes the parallel interpreters' key reads (command 123, basic keys, device 0: the
    /// "held" reads and the pressed / released edges that follow them) see `direction` as held
    /// from the next [`Self::tick`] on, `None` for no feed. An `EasyWolf` host rule, not Game.exe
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
    /// stays; the databases are the game's files' again.
    pub fn reset_game(&mut self) {
        self.interpreter = EventInterpreter::new();
        self.parallel = ParallelCommonEvents::new();
        self.parallel_events = ParallelMapEvents::new();
        self.hero = EventActor::hero();
        self.sync_hero_pattern();
        self.follower_actors = std::array::from_fn(|_| EventActor::follower());
        self.actors.clear();
        self.marks.clear();
        self.keys = KeyTracker::NONE;
        self.read_keys = KeyTracker::NONE;
        self.walk_key = None;
        self.route_sounds.clear();
        self.world.reset_game();
    }

    /// Stores whether the main event runs as system variable 13 ([`SYSTEM_EVENT_ACTIVE`]).
    fn publish_event_active(&mut self, scope: EventScope) {
        let active = i32::from(self.interpreter.is_running());
        self.world
            .variables
            .set_int(scope, SYSTEM_EVENT_ACTIVE, active);
        self.world.main_event_in_common = self.interpreter.in_common_event();
    }

    /// Sets system variable 12 "Message Showing?" from the open message: Game.exe reads it live, so
    /// the parallel events see a message from the tick it opens until the tick it closes. Only
    /// `MessageWindow::update` writes it: a choice prompt does not.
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
}

/// Pixels per tile unless the host says otherwise.
const DEFAULT_TILE_SIZE: i32 = 16;

#[cfg(test)]
mod tests;
