//! Tap on a script screen by probing a copy of the game (an `EASYWolf` host
//! prototype, not Game.exe behaviour).
//!
//! No game script reads the mouse, so a menu, a shop or a battle select cannot
//! be tapped the way a choice window can. What a script screen shows is a list
//! of pictures and its cursor is one of them, so the key presses that bring the
//! cursor to a tapped point can be found by trying them on copies of the event
//! runner: [`probe_tap_path`] presses each direction on a clone, sees which
//! picture moved, and searches for a key sequence that puts that picture's
//! rectangle on the tapped point, expanding the position whose cursor is nearest the
//! tap first (a breadth-first search would sweep a grid row by row). The real game is never touched:
//! the probe works on clones, ignores the signals and the audio a tick makes,
//! and presses only the four directions, never Confirm or Cancel.
//!
//! The probe counts probes and ticks, never time, so it builds for every target.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt;

use wolf_core::{
    Anchor, EventRunner, InputSnapshot, InterpreterSignal, MapCollision, PictureLook,
    PictureSource, Player,
};
use wolf_parsers::map::WolfMapEvent;

use crate::pointer::Swipe;

/// Ticks a key is held in a probe; the host's own press (one tick of the key,
/// [`crate::EngineHost::assist_swipes`]) is the same, so a replay is the probe.
pub const PRESS_TICKS: u32 = 1;
/// Ticks the pictures must stay as they are for a press to be settled.
pub const SETTLE_TICKS: u32 = 3;

/// The directions a probe presses, in the order it tries them.
const KEYS: [Swipe; 4] = [Swipe::Up, Swipe::Down, Swipe::Left, Swipe::Right];

/// What a probe may spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeBudget {
    /// Presses simulated on clones, the four of the cursor discovery included.
    pub max_probes: u32,
    /// Longest key sequence searched.
    pub max_depth: u32,
    /// Ticks a press may take to settle, its own tick included.
    pub max_ticks_per_press: u32,
}

impl Default for ProbeBudget {
    fn default() -> Self {
        Self {
            max_probes: 40,
            max_depth: 10,
            max_ticks_per_press: 24,
        }
    }
}

/// The picture a probe took for the cursor, and where it stands once the keys
/// of a [`ProbeResult::Found`] are pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeCursor {
    pub picture: i32,
    /// The picture's position (where its motion ends) after the keys.
    pub at: (i32, i32),
}

/// Why a probe found no key sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailure {
    /// The runner is not reading the basic keys outside a window.
    NotAScriptScreen,
    /// No picture moved in any direction (a list that scrolls under a fixed
    /// cursor, or keys that change a value).
    NoCursor,
    /// No picture moved, but one faded, changed colour or started or stopped
    /// blinking: another kind of cursor, not supported by the prototype.
    FadingCursor,
    /// More than one picture moved the way a cursor does.
    AmbiguousCursor { candidates: usize },
    /// The cursor's size cannot be measured (no metrics or an image that does
    /// not load), so it has no rectangle.
    UnmeasuredCursor,
    /// Every cursor position reachable was seen and none holds the tap;
    /// `left_screen` presses ended the screen or removed the cursor.
    Unreachable { positions: u32, left_screen: u32 },
    /// The probes, the depth or the ticks ran out first.
    BudgetExhausted,
}

impl fmt::Display for ProbeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAScriptScreen => f.write_str("not a script screen"),
            Self::NoCursor => f.write_str("no picture moved"),
            Self::FadingCursor => f.write_str(
                "the cursor fades, changes colour or blinks instead of moving (unsupported)",
            ),
            Self::AmbiguousCursor { candidates } => {
                write!(f, "{candidates} pictures move like a cursor")
            }
            Self::UnmeasuredCursor => f.write_str("the cursor picture cannot be measured"),
            Self::Unreachable {
                positions,
                left_screen,
            } => write!(
                f,
                "tap outside the {positions} cursor positions reached ({left_screen} presses left the screen)"
            ),
            Self::BudgetExhausted => f.write_str("budget exhausted"),
        }
    }
}

/// What [`probe_tap_path`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeResult {
    /// Pressing `keys` in turn puts the cursor on the tap.
    Found {
        keys: Vec<Swipe>,
        cursor: ProbeCursor,
        probes: u32,
        ticks: u32,
    },
    /// The cursor already holds the tap.
    AlreadyThere { probes: u32, ticks: u32 },
    NotFound {
        reason: ProbeFailure,
        probes: u32,
        ticks: u32,
    },
}

impl ProbeResult {
    /// Presses simulated.
    pub fn probes(&self) -> u32 {
        match self {
            Self::Found { probes, .. }
            | Self::AlreadyThere { probes, .. }
            | Self::NotFound { probes, .. } => *probes,
        }
    }

    /// Ticks simulated.
    pub fn ticks(&self) -> u32 {
        match self {
            Self::Found { ticks, .. }
            | Self::AlreadyThere { ticks, .. }
            | Self::NotFound { ticks, .. } => *ticks,
        }
    }
}

/// Whether `runner` is a script screen waiting for the basic keys: the main
/// event runs a read of them (command 123, a poll or a wait) with no message
/// or choice window open.
pub fn waits_for_basic_keys(runner: &EventRunner) -> bool {
    runner.is_busy()
        && !runner.interpreter.has_prompt()
        && runner.world.basic_key_reads.main.is_some()
}

/// The input of a press: `key` and nothing else.
pub fn key_input(key: Swipe) -> InputSnapshot {
    InputSnapshot {
        up: key == Swipe::Up,
        down: key == Swipe::Down,
        left: key == Swipe::Left,
        right: key == Swipe::Right,
        ..InputSnapshot::NONE
    }
}

/// What a tick's picture list says of the screen: each picture's id, where its
/// motion ends and the pattern shown. A picture still travelling to its target
/// does not count as a change.
type Fingerprint = Vec<(i32, PictureLook, i32)>;

fn fingerprint(runner: &EventRunner) -> Fingerprint {
    runner
        .world
        .pictures
        .iter()
        .map(|(id, picture)| (id, picture.target(), picture.pattern))
        .collect()
}

/// Counts the ticks the pictures hold still, to tell a settled screen.
#[derive(Debug, Clone, Default)]
pub struct Settling {
    last: Fingerprint,
    quiet: u32,
}

impl Settling {
    /// Starts counting from the screen `runner` shows.
    pub fn new(runner: &EventRunner) -> Self {
        Self {
            last: fingerprint(runner),
            quiet: 0,
        }
    }

    /// Notes the screen after a tick; true once it has held still for
    /// [`SETTLE_TICKS`] ticks.
    pub fn observe(&mut self, runner: &EventRunner) -> bool {
        let now = fingerprint(runner);
        if now == self.last {
            self.quiet += 1;
        } else {
            self.quiet = 0;
            self.last = now;
        }
        self.quiet >= SETTLE_TICKS
    }
}

/// A game position: the event runner and the hero it ticks with.
struct Sim {
    runner: EventRunner,
    player: Player,
}

/// What every press of a probe runs against.
struct Context<'a> {
    events: &'a [WolfMapEvent],
    world: &'a MapCollision<'a>,
    budget: ProbeBudget,
}

/// The probes and ticks spent so far.
#[derive(Debug, Clone, Copy, Default)]
struct Meter {
    probes: u32,
    ticks: u32,
}

/// A signal that ends the script screen.
fn leaves_the_screen(signal: &InterpreterSignal) -> bool {
    matches!(
        signal,
        InterpreterSignal::MapTransfer { .. }
            | InterpreterSignal::GameLoaded { .. }
            | InterpreterSignal::ReturnToTitle
            | InterpreterSignal::ExitGame
    )
}

/// Presses `key` on a clone of `from` until the screen settles. `None` when the
/// press ended the screen: a signal, a window opened, the event ended. The
/// signals and the audio the ticks make go nowhere.
fn press(from: &Sim, key: Swipe, context: &Context<'_>, meter: &mut Meter) -> Option<Sim> {
    meter.probes += 1;
    let mut sim = Sim {
        runner: from.runner.clone(),
        player: from.player.clone(),
    };
    let mut settling = Settling::new(&sim.runner);
    for tick in 0..context.budget.max_ticks_per_press.max(PRESS_TICKS) {
        let input = if tick < PRESS_TICKS {
            key_input(key)
        } else {
            InputSnapshot::NONE
        };
        meter.ticks += 1;
        let signal = sim
            .runner
            .tick(&mut sim.player, &input, context.events, context.world);
        if signal.as_ref().is_some_and(leaves_the_screen) {
            return None;
        }
        if tick < PRESS_TICKS {
            // The press itself is not a quiet tick.
            settling = Settling::new(&sim.runner);
        } else if settling.observe(&sim.runner) {
            break;
        }
    }
    waits_for_basic_keys(&sim.runner).then_some(sim)
}

/// One picture at a moment: where its motion ends and how it is anchored.
type Seen = (PictureLook, Anchor);

fn screen_of(runner: &EventRunner) -> BTreeMap<i32, Seen> {
    runner
        .world
        .pictures
        .iter()
        .map(|(id, picture)| (id, (picture.target(), picture.anchor)))
        .collect()
}

/// A picture's size in game pixels at the end of its motion: a window's own,
/// an image's cell or a text's extent as the host measures it, times the zoom.
fn size_of(runner: &EventRunner, id: i32) -> Option<(i32, i32)> {
    let picture = runner.world.pictures.get(id)?;
    let look = picture.target();
    let (width, height) = match &picture.source {
        PictureSource::Window { width, height, .. } => (*width, *height),
        _ => picture.base_size(runner.world.metrics.get()?)?,
    };
    let scale = |size: i32, percent: i32| {
        i32::try_from(i64::from(size) * i64::from(percent) / 100).unwrap_or(i32::MAX)
    };
    Some((
        scale(width, look.zoom_width),
        scale(height, look.zoom_height),
    ))
}

/// A picture's rectangle in game pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Rect {
    fn of(look: &PictureLook, anchor: Anchor, (width, height): (i32, i32)) -> Self {
        let (dx, dy) = anchor.top_left_offset(width, height);
        let left = look.x.saturating_add(dx);
        let top = look.y.saturating_add(dy);
        Self {
            left,
            top,
            right: left.saturating_add(width),
            bottom: top.saturating_add(height),
        }
    }

    /// Strictly inside.
    fn contains(&self, (x, y): (i32, i32)) -> bool {
        self.left < x && x < self.right && self.top < y && y < self.bottom
    }
}

/// How a picture changed between two screens.
enum Change {
    Same,
    Moved((i32, i32)),
    /// Resized: not a cursor.
    Resized,
    /// Same place and size, other opacity, colour or blink.
    Faded,
}

fn change_of(before: &EventRunner, after: &EventRunner, id: i32) -> Option<Change> {
    let old = before.world.pictures.get(id)?;
    let new = after.world.pictures.get(id)?;
    let (old_look, new_look) = (old.target(), new.target());
    if old.anchor != new.anchor {
        return Some(Change::Resized);
    }
    let moved = (new_look.x - old_look.x, new_look.y - old_look.y);
    let faded = old_look.opacity != new_look.opacity
        || old_look.color != new_look.color
        || old.effects.is_blinking() != new.effects.is_blinking();
    if moved == (0, 0) && !faded {
        return Some(Change::Same);
    }
    if size_of(before, id) != size_of(after, id) {
        return Some(Change::Resized);
    }
    Some(if moved == (0, 0) {
        Change::Faded
    } else {
        Change::Moved(moved)
    })
}

/// Whether a picture's moves are a cursor's: each key moves it along its own
/// axis, and only along it. The side is not tested: a list that wraps round
/// sends the cursor the long way. (A grid that wraps from one column to the
/// other breaks the rule too, so it only tells apart several movers.)
fn moves_like_a_cursor(moves: &[(Swipe, (i32, i32))]) -> bool {
    moves.iter().all(|&(key, (dx, dy))| match key {
        Swipe::Up | Swipe::Down => dx == 0 && dy != 0,
        Swipe::Left | Swipe::Right => dy == 0 && dx != 0,
    })
}

/// How the keys moved a picture: each key and the change of its position.
type Moves = Vec<(Swipe, (i32, i32))>;

/// The picture that is the cursor, from what each direction did to the screen.
fn find_cursor(start: &Sim, outcomes: &[(Swipe, Sim)]) -> Result<i32, ProbeFailure> {
    let mut moved: BTreeMap<i32, Moves> = BTreeMap::new();
    let mut faded = false;
    for (key, after) in outcomes {
        for (id, _) in start.runner.world.pictures.iter() {
            match change_of(&start.runner, &after.runner, id) {
                Some(Change::Moved(by)) => moved.entry(id).or_default().push((*key, by)),
                Some(Change::Faded) => faded = true,
                _ => {}
            }
        }
    }
    // One picture that moved is the cursor, however it wraps round. Of several,
    // those that move along the key's own axis are the cursor's kind.
    let movers: Vec<i32> = moved.keys().copied().collect();
    let candidates = match movers.as_slice() {
        [_] => movers,
        _ => movers
            .into_iter()
            .filter(|id| moves_like_a_cursor(&moved[id]))
            .collect(),
    };
    match candidates.as_slice() {
        [id] => Ok(*id),
        [] if !moved.is_empty() => Err(ProbeFailure::AmbiguousCursor {
            candidates: moved.len(),
        }),
        [] if faded => Err(ProbeFailure::FadingCursor),
        [] => Err(ProbeFailure::NoCursor),
        many => Err(ProbeFailure::AmbiguousCursor {
            candidates: many.len(),
        }),
    }
}

/// The key that undoes `key`.
fn opposite(key: Swipe) -> Swipe {
    match key {
        Swipe::Up => Swipe::Down,
        Swipe::Down => Swipe::Up,
        Swipe::Left => Swipe::Right,
        Swipe::Right => Swipe::Left,
    }
}

/// The middle of a picture's rectangle.
fn middle(look: &PictureLook, anchor: Anchor, size: (i32, i32)) -> (i32, i32) {
    let rect = Rect::of(look, anchor, size);
    (
        rect.left.saturating_add(size.0 / 2),
        rect.top.saturating_add(size.1 / 2),
    )
}

/// A cursor position reached, and how.
struct Node {
    sim: Sim,
    keys: Vec<Swipe>,
    /// How far the cursor's middle is from the tap, in pixels along both axes.
    distance: i64,
}

/// Finds the key presses that bring the cursor of the script screen `runner`
/// shows onto `tap` (game pixels), trying them on clones; `runner` and `player`
/// are not changed. See the module documentation.
pub fn probe_tap_path(
    runner: &EventRunner,
    player: &Player,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
    tap: (i32, i32),
    budget: ProbeBudget,
) -> ProbeResult {
    let mut meter = Meter::default();
    let failed = |reason: ProbeFailure, meter: Meter| ProbeResult::NotFound {
        reason,
        probes: meter.probes,
        ticks: meter.ticks,
    };
    if !waits_for_basic_keys(runner) {
        return failed(ProbeFailure::NotAScriptScreen, meter);
    }
    let context = Context {
        events,
        world,
        budget,
    };
    let start = Sim {
        runner: runner.clone(),
        player: player.clone(),
    };

    // Which picture is the cursor: press each direction once.
    let mut outcomes = Vec::new();
    let mut left_screen = 0;
    for key in KEYS {
        if meter.probes >= budget.max_probes {
            return failed(ProbeFailure::BudgetExhausted, meter);
        }
        match press(&start, key, &context, &mut meter) {
            Some(after) => outcomes.push((key, after)),
            None => left_screen += 1,
        }
    }
    let cursor = match find_cursor(&start, &outcomes) {
        Ok(id) => id,
        Err(reason) => return failed(reason, meter),
    };
    let screen = screen_of(&start.runner);
    let (look, anchor) = screen[&cursor];
    let Some(size) = size_of(&start.runner, cursor) else {
        return failed(ProbeFailure::UnmeasuredCursor, meter);
    };
    if Rect::of(&look, anchor, size).contains(tap) {
        return ProbeResult::AlreadyThere {
            probes: meter.probes,
            ticks: meter.ticks,
        };
    }

    // Which key presses put the cursor on the tap: a search over the positions
    // the cursor can be put on, nearest the tap first.
    let mut search = Search {
        cursor,
        tap,
        seen: HashSet::from([(look.x, look.y)]),
        queue: VecDeque::new(),
        left_screen,
    };
    let done = |keys: Vec<Swipe>, at: (i32, i32), meter: Meter| ProbeResult::Found {
        keys,
        cursor: ProbeCursor {
            picture: cursor,
            at,
        },
        probes: meter.probes,
        ticks: meter.ticks,
    };
    for (key, after) in outcomes {
        if let Some(at) = search.admit(after, vec![key]) {
            return done(vec![key], at, meter);
        }
    }
    let mut cut = false;
    while let Some(node) = search.next() {
        if u32::try_from(node.keys.len()).unwrap_or(u32::MAX) >= budget.max_depth {
            cut = true;
            continue;
        }
        for key in KEYS {
            // The way back is a position already seen.
            if node.keys.last().is_some_and(|&last| opposite(last) == key) {
                continue;
            }
            if meter.probes >= budget.max_probes {
                return failed(ProbeFailure::BudgetExhausted, meter);
            }
            let Some(after) = press(&node.sim, key, &context, &mut meter) else {
                search.left_screen += 1;
                continue;
            };
            let mut keys = node.keys.clone();
            keys.push(key);
            if let Some(at) = search.admit(after, keys.clone()) {
                return done(keys, at, meter);
            }
        }
    }
    if cut {
        return failed(ProbeFailure::BudgetExhausted, meter);
    }
    failed(
        ProbeFailure::Unreachable {
            positions: u32::try_from(search.seen.len()).unwrap_or(u32::MAX),
            left_screen: search.left_screen,
        },
        meter,
    )
}

/// The search's state.
struct Search {
    cursor: i32,
    tap: (i32, i32),
    /// The cursor positions reached; one seen is not expanded again.
    seen: HashSet<(i32, i32)>,
    queue: VecDeque<Node>,
    /// Presses that ended the screen or removed the cursor.
    left_screen: u32,
}

impl Search {
    /// Takes the position `sim` reached by `keys`: the cursor's place when it
    /// holds the tap, otherwise queued to be expanded if it is new.
    fn admit(&mut self, sim: Sim, keys: Vec<Swipe>) -> Option<(i32, i32)> {
        let Some(picture) = sim.runner.world.pictures.get(self.cursor) else {
            self.left_screen += 1;
            return None;
        };
        let (look, anchor) = (picture.target(), picture.anchor);
        if !self.seen.insert((look.x, look.y)) {
            return None;
        }
        let Some(size) = size_of(&sim.runner, self.cursor) else {
            self.left_screen += 1;
            return None;
        };
        if Rect::of(&look, anchor, size).contains(self.tap) {
            return Some((look.x, look.y));
        }
        let (middle_x, middle_y) = middle(&look, anchor, size);
        let distance = (i64::from(middle_x) - i64::from(self.tap.0)).abs()
            + (i64::from(middle_y) - i64::from(self.tap.1)).abs();
        self.queue.push_back(Node {
            sim,
            keys,
            distance,
        });
        None
    }

    /// The position to expand next: the one whose cursor is nearest the tap,
    /// the one reached with fewer presses among equals. Searching the nearest
    /// first, not the shallowest, keeps a grid from being swept row by row.
    fn next(&mut self) -> Option<Node> {
        let best = (0..self.queue.len())
            .min_by_key(|&at| (self.queue[at].distance, self.queue[at].keys.len()))?;
        self.queue.remove(best)
    }
}

/// One probe the host ran for a tap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRecord {
    pub result: ProbeResult,
    /// How long it took, on a host with a clock.
    pub spent_us: Option<u64>,
}

/// What the probes of a host did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeLog {
    /// Probes run.
    pub runs: u32,
    pub last: Option<ProbeRecord>,
    /// Paths pressed whose cursor ended where the probe said.
    pub replays_confirmed: u32,
    /// Paths pressed whose cursor ended elsewhere (the plain Confirm followed).
    pub replays_diverged: u32,
}

impl ProbeLog {
    pub(crate) fn record(&mut self, result: ProbeResult, spent_us: Option<u64>) {
        self.runs += 1;
        self.last = Some(ProbeRecord { result, spent_us });
    }

    pub(crate) fn note_replay(&mut self, as_predicted: bool) {
        if as_predicted {
            self.replays_confirmed += 1;
        } else {
            self.replays_diverged += 1;
        }
    }
}

/// Ticks a replay waits for a press to take or to settle before it gives up
/// and confirms where the cursor stands.
const REPLAY_PATIENCE: u32 = 48;

/// What a replay asks of the host after a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplayStep {
    Wait,
    /// Press this key (queue it as a swipe press).
    Press(Swipe),
    /// The path is done: check the cursor and press Confirm.
    Confirm,
}

/// A probe's key presses being made on the real game, one at a time and at
/// the probe's pace: the next key goes in once the screen has held still since
/// the last, as a clone's did.
#[derive(Debug, Clone)]
pub(crate) struct ProbeReplay {
    /// The keys after the first, which the host queued with the tap.
    rest: VecDeque<Swipe>,
    cursor: ProbeCursor,
    /// Counting the quiet ticks since the last press; `None` until it is made.
    settling: Option<Settling>,
    waited: u32,
}

impl ProbeReplay {
    /// A replay of `keys`, the first of which the caller queues itself.
    pub(crate) fn start(keys: &[Swipe], cursor: ProbeCursor) -> Option<Self> {
        let (_, rest) = keys.split_first()?;
        Some(Self {
            rest: rest.iter().copied().collect(),
            cursor,
            settling: None,
            waited: 0,
        })
    }

    pub(crate) fn cursor(&self) -> ProbeCursor {
        self.cursor
    }

    /// Called after every tick of the real game; `pressed` when a swipe press
    /// went into that tick.
    pub(crate) fn after_tick(&mut self, runner: &EventRunner, pressed: bool) -> ReplayStep {
        self.waited += 1;
        if pressed {
            self.settling = Some(Settling::new(runner));
            self.waited = 0;
            return ReplayStep::Wait;
        }
        let settled = self
            .settling
            .as_mut()
            .is_some_and(|settling| settling.observe(runner));
        if settled {
            self.settling = None;
            return self.rest.pop_front().map_or(ReplayStep::Confirm, |key| {
                self.waited = 0;
                ReplayStep::Press(key)
            });
        }
        if self.waited > REPLAY_PATIENCE {
            return ReplayStep::Confirm;
        }
        ReplayStep::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use wolf_core::{EventScope, NO_MAP_EVENT};
    use wolf_parsers::{EventCommand, WolfMap, WolfString, WolfTileSet};

    const SAME: i32 = -1_000_000;
    const ROW: i32 = 2_000_000;
    const KEY: i32 = 2_000_001;
    const NEXT: i32 = 2_000_002;
    /// The cursor bar and a decoy picture.
    const BAR: i32 = 10;
    const DECOY: i32 = 11;
    const BAR_SIZE: (i32, i32) = (70, 12);

    fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
        EventCommand {
            command_type: opcode,
            int_args: int_args.to_vec(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    fn at(depth: u8, mut command: EventCommand) -> EventCommand {
        command.branch_depth = depth;
        command
    }

    /// A small script screen: a bar (window picture, centre anchor, 70 x 12)
    /// stands on one of `rows`, and a direction key moves it as `next` says;
    /// Confirm closes the screen.
    struct Screen {
        rows: Vec<(i32, i32)>,
        next: fn(usize, Swipe, usize) -> usize,
        /// A second window that moves along the bar by 5 pixels a row.
        decoy: bool,
        /// The bar fades from row to row instead of moving.
        fade: bool,
    }

    fn stop_at_ends(row: usize, key: Swipe, rows: usize) -> usize {
        match key {
            Swipe::Down => (row + 1).min(rows - 1),
            Swipe::Up => row.saturating_sub(1),
            _ => row,
        }
    }

    fn wrap_around(row: usize, key: Swipe, rows: usize) -> usize {
        match key {
            Swipe::Down => (row + 1) % rows,
            Swipe::Up => (row + rows - 1) % rows,
            _ => row,
        }
    }

    fn column_list(count: i32) -> Vec<(i32, i32)> {
        (0..count).map(|i| (40, 11 + 12 * i)).collect()
    }

    impl Screen {
        fn new(count: i32) -> Self {
            Self {
                rows: column_list(count),
                next: stop_at_ends,
                decoy: false,
                fade: false,
            }
        }

        // The screens here have a handful of rows.
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        fn commands(&self) -> Vec<EventCommand> {
            let code = |key: Swipe| match key {
                Swipe::Up => 8,
                Swipe::Down => 2,
                Swipe::Left => 4,
                Swipe::Right => 6,
            };
            let window = |id: i32, (w, h): (i32, i32), (x, y): (i32, i32)| EventCommand {
                str_args: vec![WolfString::new("SystemFile/WindowBase.png")],
                ..command(150, &[0x1030, id, 0, w, h, 1, 255, x, y, 100, 0])
            };
            let (x0, y0) = self.rows[0];
            let mut commands = vec![window(BAR, BAR_SIZE, (x0, y0))];
            if self.decoy {
                commands.push(window(DECOY, (30, 30), (5, 5)));
            }
            commands.push(command(170, &[]));
            commands.push(at(1, command(123, &[KEY, 0x81])));
            // The next row goes to NEXT so one key moves the cursor once.
            commands.push(at(1, command(121, &[NEXT, ROW, 0, 0])));
            for row in 0..self.rows.len() {
                for key in KEYS {
                    let target = (self.next)(row, key, self.rows.len());
                    if target == row {
                        continue;
                    }
                    commands.push(at(1, command(111, &[1, ROW, row as i32, 2])));
                    commands.push(at(1, command(401, &[1])));
                    commands.push(at(2, command(111, &[1, KEY, code(key), 2])));
                    commands.push(at(2, command(401, &[1])));
                    commands.push(at(3, command(121, &[NEXT, target as i32, 0, 0])));
                    commands.push(at(2, command(499, &[])));
                    commands.push(at(1, command(499, &[])));
                }
            }
            commands.push(at(1, command(121, &[ROW, NEXT, 0, 0])));
            for (row, &(x, y)) in self.rows.iter().enumerate() {
                commands.push(at(1, command(111, &[1, ROW, row as i32, 2])));
                commands.push(at(1, command(401, &[1])));
                let mut place = vec![1, BAR, 0, SAME, SAME, SAME, SAME, x, y];
                if self.fade {
                    place = vec![
                        1,
                        BAR,
                        0,
                        SAME,
                        SAME,
                        SAME,
                        255 - 20 * row as i32,
                        SAME,
                        SAME,
                    ];
                }
                commands.push(at(2, command(150, &place)));
                if self.decoy {
                    let step = 5 * row as i32;
                    let place = vec![1, DECOY, 0, SAME, SAME, SAME, SAME, 5, 5 + step];
                    commands.push(at(2, command(150, &place)));
                }
                commands.push(at(1, command(499, &[])));
            }
            // Confirm closes the screen.
            commands.push(at(1, command(111, &[1, KEY, 10, 2])));
            commands.push(at(1, command(401, &[1])));
            commands.push(at(2, command(150, &[2, BAR, 0, 0])));
            commands.push(at(2, command(171, &[])));
            commands.push(at(1, command(499, &[])));
            commands.push(command(498, &[]));
            commands
        }

        /// A runner showing this screen, a few ticks in.
        fn runner(&self) -> (EventRunner, Player, WolfMap, WolfTileSet) {
            let mut runner = EventRunner::new();
            runner.map_id = 1;
            let scope = EventScope {
                map_id: 1,
                event_id: NO_MAP_EVENT,
            };
            runner.interpreter.start(scope, &self.commands());
            let (map, tileset) = floor();
            let mut player = Player::new(4, 4);
            {
                let world = MapCollision::new(&map, &tileset);
                for _ in 0..8 {
                    runner.tick(&mut player, &InputSnapshot::NONE, &[], &world);
                }
            }
            (runner, player, map, tileset)
        }
    }

    fn floor() -> (WolfMap, WolfTileSet) {
        let map = WolfMap {
            is_utf8: true,
            version: 0x67,
            name: WolfString::default(),
            tileset_id: 0,
            width: 8,
            height: 8,
            layer_count: 1,
            tiles: vec![0; 64],
            events: Vec::new(),
            footer_byte: 0x66,
        };
        let tileset = WolfTileSet {
            name: WolfString::new("test"),
            base_tileset_file: WolfString::default(),
            auto_tile_files: Vec::new(),
            tag_numbers: vec![0; 64],
            passability_flags: vec![0; 64],
        };
        (map, tileset)
    }

    fn probe(screen: &Screen, tap: (i32, i32), budget: ProbeBudget) -> ProbeResult {
        let (runner, player, map, tileset) = screen.runner();
        let before = (runner.clone(), player.clone());
        let world = MapCollision::new(&map, &tileset);
        let result = probe_tap_path(&runner, &player, &[], &world, tap, budget);
        assert!(
            runner == before.0 && player == before.1,
            "the probe changed the game"
        );
        result
    }

    fn found_keys(result: &ProbeResult) -> Vec<Swipe> {
        match result {
            ProbeResult::Found { keys, .. } => keys.clone(),
            other => panic!("expected a path, got {other:?}"),
        }
    }

    #[test]
    fn a_tap_on_the_cursor_is_already_there() {
        let result = probe(&Screen::new(5), (40, 11), ProbeBudget::default());
        assert!(
            matches!(result, ProbeResult::AlreadyThere { .. }),
            "{result:?}"
        );
        // Only the discovery's four presses were spent.
        assert_eq!(result.probes(), 4);
    }

    #[test]
    fn the_next_row_is_one_press_away() {
        let result = probe(&Screen::new(5), (40, 23), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down]);
        let ProbeResult::Found { cursor, .. } = result else {
            unreachable!()
        };
        assert_eq!(
            cursor,
            ProbeCursor {
                picture: BAR,
                at: (40, 23)
            }
        );
    }

    #[test]
    fn a_row_three_down_takes_three_presses() {
        let result = probe(&Screen::new(5), (40, 11 + 36), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down; 3]);
        assert!(result.probes() > 4 && result.ticks() > 0);
    }

    #[test]
    fn the_shortest_way_round_a_wrapping_list_is_found() {
        let screen = Screen {
            next: wrap_around,
            ..Screen::new(5)
        };
        // Up from the first row wraps to the last: one press, not four.
        let result = probe(&screen, (40, 11 + 48), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Up]);
        // A position seen twice is not expanded again: the search ends.
        let result = probe(&screen, (300, 300), ProbeBudget::default());
        assert_eq!(
            result,
            ProbeResult::NotFound {
                reason: ProbeFailure::Unreachable {
                    positions: 5,
                    left_screen: 0
                },
                probes: result.probes(),
                ticks: result.ticks(),
            }
        );
    }

    #[test]
    fn a_tap_outside_every_cursor_position_is_unreachable() {
        let result = probe(&Screen::new(3), (300, 200), ProbeBudget::default());
        let ProbeResult::NotFound { reason, .. } = result else {
            panic!("{result:?}")
        };
        assert_eq!(
            reason,
            ProbeFailure::Unreachable {
                positions: 3,
                left_screen: 0
            }
        );
    }

    #[test]
    fn two_pictures_moving_like_a_cursor_are_ambiguous() {
        let screen = Screen {
            decoy: true,
            ..Screen::new(4)
        };
        let result = probe(&screen, (40, 35), ProbeBudget::default());
        let ProbeResult::NotFound { reason, .. } = result else {
            panic!("{result:?}")
        };
        assert_eq!(reason, ProbeFailure::AmbiguousCursor { candidates: 2 });
    }

    #[test]
    fn a_cursor_that_fades_is_reported_as_unsupported() {
        let screen = Screen {
            fade: true,
            ..Screen::new(4)
        };
        let result = probe(&screen, (40, 35), ProbeBudget::default());
        let ProbeResult::NotFound { reason, .. } = result else {
            panic!("{result:?}")
        };
        assert_eq!(reason, ProbeFailure::FadingCursor);
    }

    #[test]
    fn a_probe_that_runs_out_of_probes_says_so() {
        let budget = ProbeBudget {
            max_probes: 6,
            ..ProbeBudget::default()
        };
        let result = probe(&Screen::new(8), (40, 11 + 84), budget);
        let ProbeResult::NotFound { reason, probes, .. } = result else {
            panic!("{result:?}")
        };
        assert_eq!(reason, ProbeFailure::BudgetExhausted);
        assert_eq!(probes, 6);
        // The depth is a budget too.
        let budget = ProbeBudget {
            max_depth: 2,
            ..ProbeBudget::default()
        };
        let result = probe(&Screen::new(8), (40, 11 + 84), budget);
        let ProbeResult::NotFound { reason, .. } = result else {
            panic!("{result:?}")
        };
        assert_eq!(reason, ProbeFailure::BudgetExhausted);
    }

    #[test]
    fn the_clone_path_presses_a_direction_and_never_confirm_or_cancel() {
        for key in KEYS {
            let input = key_input(key);
            assert!(!input.action && !input.cancel, "{key:?}");
            let held = [input.up, input.down, input.left, input.right];
            assert_eq!(held.iter().filter(|&&h| h).count(), 1, "{key:?}");
        }
        // Confirm closes this screen: a path found past it never pressed it.
        let result = probe(&Screen::new(4), (40, 11 + 36), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down; 3]);
    }

    #[test]
    fn a_runner_that_is_no_script_screen_is_refused() {
        let (map, tileset) = floor();
        let world = MapCollision::new(&map, &tileset);
        let runner = EventRunner::new();
        let result = probe_tap_path(
            &runner,
            &Player::new(4, 4),
            &[],
            &world,
            (10, 10),
            ProbeBudget::default(),
        );
        assert_eq!(
            result,
            ProbeResult::NotFound {
                reason: ProbeFailure::NotAScriptScreen,
                probes: 0,
                ticks: 0
            }
        );
    }

    #[test]
    fn a_screen_that_holds_still_settles_after_the_quiet_ticks() {
        let (mut runner, mut player, map, tileset) = Screen::new(3).runner();
        let world = MapCollision::new(&map, &tileset);
        let mut settling = Settling::new(&runner);
        let mut ticks = 0;
        loop {
            runner.tick(&mut player, &InputSnapshot::NONE, &[], &world);
            ticks += 1;
            if settling.observe(&runner) {
                break;
            }
            assert!(ticks < 20);
        }
        assert_eq!(ticks, SETTLE_TICKS);
    }
}
