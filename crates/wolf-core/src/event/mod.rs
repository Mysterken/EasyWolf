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

mod main_event;
mod map;
mod occupancy;
mod routes;
mod triggers;
use self::routes::*;
mod characters;
mod movement;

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
}

/// Pixels per tile unless the host says otherwise.
const DEFAULT_TILE_SIZE: i32 = 16;
/// The screen of a game whose system variables 116 / 117 were never set.
const DEFAULT_SCREEN: (i32, i32) = (320, 240);

#[cfg(test)]
mod tests;
