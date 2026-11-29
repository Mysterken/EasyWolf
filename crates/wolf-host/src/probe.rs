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

use std::collections::{HashMap, VecDeque};
use std::fmt;

use wolf_core::picture::PictureLook;
use wolf_core::{EventRunner, InputSnapshot, InterpreterSignal, MapCollision, Player};
use wolf_parsers::map::WolfMapEvent;

use crate::pointer::Swipe;
pub use crate::probe_cursor::{
    Changed, CursorKind, CursorReader, Fields, NoCursor, ProbeCursor, Rect, Seat,
};
use crate::probe_cursor::{Outcome, discover};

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

impl ProbeBudget {
    /// For the map of a whole screen: every position and four keys at each.
    pub fn for_map() -> Self {
        Self {
            max_probes: 240,
            max_depth: 40,
            max_ticks_per_press: 24,
        }
    }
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

/// Why a probe found no key sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeFailure {
    /// The runner is not reading the basic keys outside a window.
    NotAScriptScreen,
    /// Nothing but the screen's own animation changed with any key (a list that
    /// scrolls under a fixed cursor, a screen that redraws every picture as it was,
    /// or keys that only change a value).
    NoCursor,
    /// Pictures changed their effects, opacity, colour or pattern with a key, but no
    /// row stands out among its siblings (more than two looks, or two siblings and
    /// no blink to tell them apart).
    NoRowSetApart,
    /// Left or Right changes a text in place and no cursor can be followed (a
    /// settings screen): left alone, the probe presses nothing on it.
    ValueScreen,
    /// None of the four directions changes any picture, once the screen's own animation is
    /// left out: a screen with one entry (a chooser with a single member, a list with one item)
    /// or one that only waits for a key. The host reads a tap there as Confirm. Narrow on
    /// purpose: a screen that answers a key in any way, or that a key leaves, is not this.
    NothingToChoose,
    /// More than one picture moved the way a cursor does, or both a picture that
    /// moves and a row set apart changed.
    AmbiguousCursor {
        /// How many pictures qualify.
        candidates: usize,
    },
    /// The cursor's size cannot be measured (no metrics or an image that does
    /// not load), so it has no rectangle.
    UnmeasuredCursor,
    /// Every cursor position reachable was seen and none holds the tap;
    /// `left_screen` presses ended the screen or removed the cursor.
    Unreachable {
        /// Cursor positions seen.
        positions: u32,
        /// Presses that ended the screen or removed the cursor.
        left_screen: u32,
    },
    /// The probes, the depth or the ticks ran out first.
    BudgetExhausted,
}

impl From<NoCursor> for ProbeFailure {
    fn from(reason: NoCursor) -> Self {
        match reason {
            NoCursor::Nothing => Self::NoCursor,
            NoCursor::NoneSetApart => Self::NoRowSetApart,
            NoCursor::ValueScreen => Self::ValueScreen,
            NoCursor::NothingToChoose => Self::NothingToChoose,
            NoCursor::Ambiguous { candidates } => Self::AmbiguousCursor { candidates },
            NoCursor::Unmeasured => Self::UnmeasuredCursor,
        }
    }
}

impl fmt::Display for ProbeFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAScriptScreen => f.write_str("not a script screen"),
            Self::NoCursor => f.write_str("no picture moved"),
            Self::ValueScreen => {
                f.write_str("Left / Right change a value in place on this screen (unsupported)")
            }
            Self::NothingToChoose => f.write_str("nothing to choose: no key changes anything"),
            Self::NoRowSetApart => f.write_str(
                "pictures change their look with a key but no row stands out among its siblings",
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
        /// The key presses, in order.
        keys: Vec<Swipe>,
        /// The cursor position the keys lead to.
        cursor: ProbeCursor,
        /// Reads the cursor of this screen on the real game.
        reader: CursorReader,
        /// Probes run to find the path.
        probes: u32,
        /// Ticks the probes ran.
        ticks: u32,
    },
    /// The cursor already holds the tap.
    AlreadyThere {
        /// Probes run before the check.
        probes: u32,
        /// Ticks the probes ran.
        ticks: u32,
    },
    /// No path was found.
    NotFound {
        /// Why the search stopped.
        reason: ProbeFailure,
        /// Probes run before it stopped.
        probes: u32,
        /// Ticks the probes ran.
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

/// A clone of `from` left alone for as long as a press may take, to see what the screen does by
/// itself.
fn idle(from: &Sim, context: &Context<'_>, meter: &mut Meter) -> Sim {
    meter.probes += 1;
    let mut sim = Sim {
        runner: from.runner.clone(),
        player: from.player.clone(),
    };
    for _ in 0..context.budget.max_ticks_per_press {
        meter.ticks += 1;
        sim.runner.tick(
            &mut sim.player,
            &InputSnapshot::NONE,
            context.events,
            context.world,
        );
    }
    sim
}

/// The key's slot in [`KEYS`].
fn slot(key: Swipe) -> usize {
    KEYS.iter().position(|&known| known == key).unwrap_or(0)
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

/// What pressing a key at a cursor position did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// Not tried yet.
    Unprobed,
    /// Not tried, and not wanted: the way back in a search for one position.
    Skipped,
    /// The cursor stayed.
    Stay,
    /// The screen ended or the cursor went.
    Gone,
    /// The cursor went to this node.
    To(usize),
}

/// A cursor position reached.
struct Node {
    seat: Seat,
    /// The game at this position, until all its keys are tried.
    sim: Option<Sim>,
    depth: u32,
    came_by: Option<Swipe>,
    edges: [Edge; 4],
}

/// How an exploration ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Explored {
    /// A node holds the point searched for.
    Found(usize),
    /// Every position the keys reach was seen.
    Complete,
    /// The probes ran out, or the depth cut the search short.
    OutOfBudget,
    /// The probes asked for in this call are spent; call again.
    More,
}

/// The shortest key presses from node `from` to node `to` over the edges tried.
fn shortest_path(edges: &[[Edge; 4]], from: usize, to: usize) -> Option<Vec<Swipe>> {
    let mut came: Vec<Option<(usize, Swipe)>> = vec![None; edges.len()];
    let mut seen = vec![false; edges.len()];
    seen[from] = true;
    let mut queue = VecDeque::from([from]);
    while let Some(at) = queue.pop_front() {
        if at == to {
            let mut keys = Vec::new();
            let mut here = to;
            while let Some((back, key)) = came[here] {
                keys.push(key);
                here = back;
            }
            keys.reverse();
            return Some(keys);
        }
        for key in KEYS {
            if let Edge::To(next) = edges[at][slot(key)]
                && !seen[next]
            {
                seen[next] = true;
                came[next] = Some((at, key));
                queue.push_back(next);
            }
        }
    }
    None
}

/// For every key that was tried and moved the cursor, takes the opposite key (one of `keys`, and
/// not tried where the cursor landed) to bring it back. Without this the cursor, once on the edge
/// of a map cut short, would have no path to any other position of it. The guess costs nothing when
/// wrong: a path is pressed one key at a time with no Confirm, and stops where the cursor is not
/// where it should be ([`ProbeReplay`]).
fn assume_the_way_back(edges: &mut [[Edge; 4]], keys: &[Swipe]) {
    for from in 0..edges.len() {
        for key in KEYS {
            let back = opposite(key);
            if let Edge::To(to) = edges[from][slot(key)]
                && keys.contains(&back)
                && edges[to][slot(back)] == Edge::Unprobed
            {
                edges[to][slot(back)] = Edge::To(from);
            }
        }
    }
}

/// A resumable search over the positions the cursor of a script screen can be put on, by trying key
/// presses on clones of the game. The real game is never touched.
pub struct Explorer {
    reader: CursorReader,
    /// The keys explored: all four but the ones that change a value in place.
    keys: Vec<Swipe>,
    nodes: Vec<Node>,
    seen: HashMap<ProbeCursor, usize>,
    /// Looking for the position holding this point: nearest first, no way back.
    aim: Option<(i32, i32)>,
    budget: ProbeBudget,
    meter: Meter,
    left_screen: u32,
    /// A node was not expanded because of the depth.
    cut: bool,
    /// The node whose keys are being tried.
    current: Option<usize>,
    /// What the discovery saw of the screen.
    pub changed: Changed,
}

/// Why a probe stopped before an exploration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartFailure {
    /// Why it stopped.
    pub reason: ProbeFailure,
    /// Probes run before it stopped.
    pub probes: u32,
    /// Ticks the probes ran.
    pub ticks: u32,
}

impl Explorer {
    /// Learns which picture is the cursor of the script screen `runner` shows (a baseline with no
    /// key and the four directions, five probes) and stands on the first position. `aim` is the
    /// point to find, if any.
    pub fn start(
        runner: &EventRunner,
        player: &Player,
        events: &[WolfMapEvent],
        world: &MapCollision<'_>,
        aim: Option<(i32, i32)>,
        budget: ProbeBudget,
    ) -> Result<Self, StartFailure> {
        let mut meter = Meter::default();
        let failed = |reason: ProbeFailure, meter: Meter| StartFailure {
            reason,
            probes: meter.probes,
            ticks: meter.ticks,
        };
        if !waits_for_basic_keys(runner) {
            return Err(failed(ProbeFailure::NotAScriptScreen, meter));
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
        // The screen left alone for as long as a press may take.
        let alone = idle(&start, &context, &mut meter);
        let mut outcomes = Vec::new();
        let mut left_screen = 0;
        for key in KEYS {
            if meter.probes >= budget.max_probes {
                return Err(failed(ProbeFailure::BudgetExhausted, meter));
            }
            match press(&start, key, &context, &mut meter) {
                Some(after) => outcomes.push((key, after)),
                None => left_screen += 1,
            }
        }
        let views: Vec<Outcome<'_>> = outcomes
            .iter()
            .map(|(key, sim)| Outcome {
                key: *key,
                runner: &sim.runner,
            })
            .collect();
        let (found, changed) = discover(&start.runner, &alone.runner, &views);
        let discovery = found.map_err(|reason| {
            // A key that ended the screen did something: it is not a screen with nothing to choose.
            let reason = match reason {
                NoCursor::NothingToChoose if left_screen > 0 => NoCursor::Nothing,
                other => other,
            };
            failed(ProbeFailure::from(reason), meter)
        })?;
        let keys: Vec<Swipe> = KEYS
            .into_iter()
            .filter(|key| !discovery.value_keys.contains(key))
            .collect();
        let reader = discovery.reader;
        let Some(seat) = reader.read(&start.runner) else {
            return Err(failed(ProbeFailure::UnmeasuredCursor, meter));
        };
        let mut explorer = Self {
            reader,
            keys,
            nodes: vec![Node {
                seat,
                sim: Some(start),
                depth: 0,
                came_by: None,
                edges: [Edge::Unprobed; 4],
            }],
            seen: HashMap::from([(seat.cursor, 0)]),
            aim,
            budget,
            meter,
            left_screen,
            cut: false,
            current: None,
            changed,
        };
        // The discovery's presses are the first node's edges.
        for (key, sim) in outcomes {
            if explorer.keys.contains(&key) {
                explorer.land(0, key, Some(sim));
            }
        }
        for key in KEYS {
            if !explorer.keys.contains(&key) {
                explorer.nodes[0].edges[slot(key)] = Edge::Skipped;
            }
        }
        Ok(explorer)
    }

    /// The probes and ticks spent so far.
    pub fn spent(&self) -> (u32, u32) {
        (self.meter.probes, self.meter.ticks)
    }

    /// The keys the screen is explored with.
    pub fn keys(&self) -> &[Swipe] {
        &self.keys
    }

    /// The reader of the screen's cursor.
    pub fn reader(&self) -> &CursorReader {
        &self.reader
    }

    /// The first position's seat.
    pub fn first_seat(&self) -> Seat {
        self.nodes[0].seat
    }

    /// The seat of node `index`.
    pub fn seat(&self, index: usize) -> Seat {
        self.nodes[index].seat
    }

    /// Positions reached so far.
    pub fn positions(&self) -> usize {
        self.nodes.len()
    }

    /// Presses that ended the screen or removed the cursor.
    pub fn left_screen(&self) -> u32 {
        self.left_screen
    }

    /// Where pressing `key` at node `from` led, if it was tried and moved the cursor.
    fn lands(&mut self, from: usize, key: Swipe, after: Option<Sim>) -> Edge {
        let Some(after) = after else {
            self.left_screen += 1;
            return Edge::Gone;
        };
        let Some(seat) = self.reader.read(&after.runner) else {
            self.left_screen += 1;
            return Edge::Gone;
        };
        if seat.cursor == self.nodes[from].seat.cursor {
            return Edge::Stay;
        }
        if let Some(&known) = self.seen.get(&seat.cursor) {
            return Edge::To(known);
        }
        let index = self.nodes.len();
        let depth = self.nodes[from].depth + 1;
        self.seen.insert(seat.cursor, index);
        self.nodes.push(Node {
            seat,
            sim: Some(after),
            depth,
            came_by: Some(key),
            edges: [Edge::Unprobed; 4],
        });
        Edge::To(index)
    }

    fn land(&mut self, from: usize, key: Swipe, after: Option<Sim>) {
        let edge = self.lands(from, key, after);
        self.nodes[from].edges[slot(key)] = edge;
    }

    /// The node to try the keys of next: nearest the aim, else the oldest.
    fn frontier(&mut self) -> Option<usize> {
        let mut best: Option<(usize, (i64, u32))> = None;
        for (index, node) in self.nodes.iter().enumerate() {
            if node.sim.is_none() {
                continue;
            }
            if node.depth >= self.budget.max_depth {
                self.cut = true;
                continue;
            }
            let rank = (
                self.aim.map_or(0, |aim| node.seat.rect.distance_to(aim)),
                node.depth,
            );
            if best.is_none_or(|(_, known)| rank < known) {
                best = Some((index, rank));
            }
        }
        best.map(|(index, _)| index)
    }

    /// Tries up to `probes` more key presses.
    pub fn step(
        &mut self,
        events: &[WolfMapEvent],
        world: &MapCollision<'_>,
        probes: u32,
    ) -> Explored {
        let context = Context {
            events,
            world,
            budget: self.budget,
        };
        let mut left = probes;
        loop {
            if let Some(aim) = self.aim
                && let Some(index) = self.nodes.iter().position(|n| n.seat.rect.contains(aim))
            {
                return Explored::Found(index);
            }
            let Some(node) = self.current.or_else(|| self.frontier()) else {
                return if self.cut {
                    Explored::OutOfBudget
                } else {
                    Explored::Complete
                };
            };
            self.current = Some(node);
            let next_key = self
                .keys
                .iter()
                .copied()
                .find(|&key| self.nodes[node].edges[slot(key)] == Edge::Unprobed);
            let Some(key) = next_key else {
                self.nodes[node].sim = None;
                self.current = None;
                continue;
            };
            // Looking for one position, the way back is a position already seen.
            if self.aim.is_some() && self.nodes[node].came_by.is_some_and(|c| opposite(c) == key) {
                self.nodes[node].edges[slot(key)] = Edge::Skipped;
                continue;
            }
            if self.meter.probes >= self.budget.max_probes {
                return Explored::OutOfBudget;
            }
            if left == 0 {
                return Explored::More;
            }
            left -= 1;
            let after = self.nodes[node]
                .sim
                .as_ref()
                .and_then(|sim| press(sim, key, &context, &mut self.meter));
            self.land(node, key, after);
        }
    }

    /// The shortest key presses from node `from` to node `to` over the edges tried.
    pub fn path(&self, from: usize, to: usize) -> Option<Vec<Swipe>> {
        let edges: Vec<[Edge; 4]> = self.nodes.iter().map(|node| node.edges).collect();
        shortest_path(&edges, from, to)
    }

    /// Whether every edge of every position was tried (no budget or depth cut the exploration).
    pub fn is_complete(&self) -> bool {
        !self.cut
            && self.nodes.iter().all(|node| {
                node.edges
                    .iter()
                    .all(|edge| !matches!(edge, Edge::Unprobed))
            })
    }

    /// The finished exploration as a map of the screen's cursor positions. One the budget cut
    /// short has positions whose keys were never tried; there each key is taken to undo the
    /// opposite one that led to the position.
    pub fn into_map(self) -> NodeMap {
        let complete = self.is_complete();
        let mut edges: Vec<[Edge; 4]> = self.nodes.iter().map(|node| node.edges).collect();
        if !complete {
            assume_the_way_back(&mut edges, &self.keys);
        }
        NodeMap {
            reader: self.reader,
            keys: self.keys,
            seats: self.nodes.iter().map(|node| node.seat).collect(),
            edges,
            complete,
            probes: self.meter.probes,
            ticks: self.meter.ticks,
        }
    }
}

/// The cursor positions of a script screen, their hit rectangles and the key presses between
/// them, as an [`Explorer`] found them. A map the budget cut short ([`Self::is_complete`] false)
/// holds only some of the screen's positions.
#[derive(Debug, Clone)]
pub struct NodeMap {
    reader: CursorReader,
    keys: Vec<Swipe>,
    seats: Vec<Seat>,
    edges: Vec<[Edge; 4]>,
    complete: bool,
    /// Probes run to explore the screen.
    pub probes: u32,
    /// Ticks the probes ran.
    pub ticks: u32,
}

impl NodeMap {
    /// Every position was reached and every key tried at it, so the paths are the shortest.
    /// Otherwise positions may be missing and a path may rest on an untried key undoing its
    /// opposite.
    pub fn is_complete(&self) -> bool {
        self.complete
    }

    /// Returns the number of cursor positions found.
    pub fn len(&self) -> usize {
        self.seats.len()
    }

    /// Returns whether no cursor position was found.
    pub fn is_empty(&self) -> bool {
        self.seats.is_empty()
    }

    /// The reader of the screen's cursor.
    pub fn reader(&self) -> &CursorReader {
        &self.reader
    }

    /// The keys the map was explored with.
    pub fn keys(&self) -> &[Swipe] {
        &self.keys
    }

    /// Returns the position at `index`.
    pub fn seat(&self, index: usize) -> Seat {
        self.seats[index]
    }

    /// The node of a cursor position.
    pub fn index_of(&self, cursor: ProbeCursor) -> Option<usize> {
        self.seats.iter().position(|seat| seat.cursor == cursor)
    }

    /// The node whose rectangle holds `point`; of several, the one whose middle is nearest.
    pub fn node_at(&self, point: (i32, i32)) -> Option<usize> {
        (0..self.seats.len())
            .filter(|&index| self.seats[index].rect.contains(point))
            .min_by_key(|&index| self.seats[index].rect.distance_to(point))
    }

    /// The shortest key presses from node `from` to node `to` over the map's edges.
    pub fn path(&self, from: usize, to: usize) -> Option<Vec<Swipe>> {
        shortest_path(&self.edges, from, to)
    }
}

/// Finds the key presses that bring the cursor of the script screen `runner` shows onto `tap`
/// (game pixels), trying them on clones; `runner` and `player` are not changed. See the module
/// documentation.
pub fn probe_tap_path(
    runner: &EventRunner,
    player: &Player,
    events: &[WolfMapEvent],
    world: &MapCollision<'_>,
    tap: (i32, i32),
    budget: ProbeBudget,
) -> ProbeResult {
    let mut explorer = match Explorer::start(runner, player, events, world, Some(tap), budget) {
        Ok(explorer) => explorer,
        Err(failure) => {
            return ProbeResult::NotFound {
                reason: failure.reason,
                probes: failure.probes,
                ticks: failure.ticks,
            };
        }
    };
    if explorer.first_seat().rect.contains(tap) {
        let (probes, ticks) = explorer.spent();
        return ProbeResult::AlreadyThere { probes, ticks };
    }
    let outcome = explorer.step(events, world, u32::MAX);
    let (probes, ticks) = explorer.spent();
    match outcome {
        Explored::Found(index) => match explorer.path(0, index) {
            Some(keys) => ProbeResult::Found {
                keys,
                cursor: explorer.seat(index).cursor,
                reader: explorer.reader().clone(),
                probes,
                ticks,
            },
            None => ProbeResult::NotFound {
                reason: ProbeFailure::BudgetExhausted,
                probes,
                ticks,
            },
        },
        Explored::OutOfBudget | Explored::More => ProbeResult::NotFound {
            reason: ProbeFailure::BudgetExhausted,
            probes,
            ticks,
        },
        Explored::Complete => ProbeResult::NotFound {
            reason: ProbeFailure::Unreachable {
                positions: u32::try_from(explorer.positions()).unwrap_or(u32::MAX),
                left_screen: explorer.left_screen(),
            },
            probes,
            ticks,
        },
    }
}

/// One probe the host ran for a tap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeRecord {
    /// What the probe found.
    pub result: ProbeResult,
    /// How long it took, on a host with a clock.
    pub spent_us: Option<u64>,
}

/// What the probes of a host did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeLog {
    /// Probes run.
    pub runs: u32,
    /// The most recent probe, `None` before the first.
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

/// Ticks a replay waits for a press to take or to settle before it gives up.
const REPLAY_PATIENCE: u32 = 48;

/// What a replay asks of the host after a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplayStep {
    Wait,
    /// Press this key (queue it as a swipe press).
    Press(Swipe),
    /// The path is done: check where the cursor stands. A tap that moved the cursor, or a
    /// drag, never presses Confirm after it.
    Done,
}

/// A probe's key presses being made on the real game, one at a time and at
/// the probe's pace: the next key goes in once the screen has held still since
/// the last, as a clone's did.
#[derive(Debug, Clone)]
pub(crate) struct ProbeReplay {
    /// The keys after the first, which the host queued with the tap.
    rest: VecDeque<Swipe>,
    cursor: ProbeCursor,
    reader: CursorReader,
    /// Counting the quiet ticks since the last press; `None` until it is made.
    settling: Option<Settling>,
    waited: u32,
}

impl ProbeReplay {
    /// A replay of `keys`, the first of which the caller queues itself.
    pub(crate) fn start(keys: &[Swipe], cursor: ProbeCursor, reader: CursorReader) -> Option<Self> {
        let (_, rest) = keys.split_first()?;
        Some(Self {
            rest: rest.iter().copied().collect(),
            cursor,
            reader,
            settling: None,
            waited: 0,
        })
    }

    /// Where the keys were meant to leave the cursor.
    pub(crate) fn cursor(&self) -> ProbeCursor {
        self.cursor
    }

    /// Whether the real game's cursor stands where the probe said.
    pub(crate) fn landed(&self, runner: &EventRunner) -> bool {
        self.reader
            .read(runner)
            .is_some_and(|seat| seat.cursor == self.cursor)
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
            return self.rest.pop_front().map_or(ReplayStep::Done, |key| {
                self.waited = 0;
                ReplayStep::Press(key)
            });
        }
        if self.waited > REPLAY_PATIENCE {
            return ReplayStep::Done;
        }
        ReplayStep::Wait
    }
}

#[cfg(test)]
pub(crate) mod tests {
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
    /// The row windows of a screen that marks its selection on them (picture ids `ROWS_AT + row`),
    /// a window that shakes by itself and a value text.
    const ROWS_AT: i32 = 20;
    const ANIM: i32 = 12;
    const VALUE: i32 = 13;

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
    pub(crate) struct Screen {
        rows: Vec<(i32, i32)>,
        next: fn(usize, Swipe, usize) -> usize,
        /// A second window that moves along the bar by 5 pixels a row.
        decoy: bool,
        /// The bar fades from row to row instead of moving.
        fade: bool,
        /// The bar moves from row to row.
        bar: bool,
        /// A window per row; the selected one is tinted by a colour effect.
        tint: bool,
        /// A window per row; the others are dimmed.
        dim: bool,
        /// A window of the rows' size that shakes by itself with no key.
        anim: bool,
        /// Left and Right change a text in place.
        values: bool,
        /// This one key's code (8 Up, 2 Down, 4 Left, 6 Right) changes a text in place.
        flash: Option<i32>,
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
        pub(crate) fn new(count: i32) -> Self {
            Self {
                rows: column_list(count),
                next: stop_at_ends,
                decoy: false,
                fade: false,
                bar: true,
                tint: false,
                dim: false,
                anim: false,
                values: false,
                flash: None,
            }
        }

        /// Row windows, the selected one tinted; nothing moves.
        fn tinted(count: i32) -> Self {
            Self {
                bar: false,
                tint: true,
                ..Self::new(count)
            }
        }

        /// A settings screen: Left and Right change a value, Up and Down select
        /// nothing, so the probe finds no map ([`ProbeFailure::ValueScreen`]).
        pub(crate) fn value_screen(count: i32) -> Self {
            Self {
                next: |row, _, _| row,
                values: true,
                ..Self::tinted(count)
            }
        }

        // The screens here have a handful of rows.
        #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
        pub(crate) fn commands(&self) -> Vec<EventCommand> {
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
            let mut commands = Vec::new();
            if self.bar {
                commands.push(window(BAR, BAR_SIZE, (x0, y0)));
            }
            if self.tint || self.dim {
                for (row, &at) in self.rows.iter().enumerate() {
                    commands.push(window(ROWS_AT + row as i32, BAR_SIZE, at));
                }
            }
            // The first row starts selected.
            if self.tint {
                commands.push(command(290, &[16, 0, ROWS_AT, ROWS_AT, 100, 0, 0]));
            }
            if self.dim {
                for other in 1..self.rows.len() {
                    let dim = [
                        1,
                        ROWS_AT + other as i32,
                        0,
                        SAME,
                        SAME,
                        SAME,
                        100,
                        SAME,
                        SAME,
                    ];
                    commands.push(command(150, &dim));
                }
            }
            if self.anim {
                // A shake that never ends, on a cycle that 24 ticks do not divide.
                commands.push(window(ANIM, BAR_SIZE, (200, 5)));
                commands.push(command(290, &[48, 5, ANIM, ANIM, 6, 6, 100_000]));
            }
            if self.values || self.flash.is_some() {
                commands.push(self.text(VALUE, "-"));
            }
            if self.decoy {
                commands.push(window(DECOY, (30, 30), (5, 5)));
            }
            commands.push(command(170, &[]));
            commands.push(at(1, command(123, &[KEY, 0x81])));
            if self.values {
                for (code, text) in [(4, "L"), (6, "R")] {
                    commands.push(at(1, command(111, &[1, KEY, code, 2])));
                    commands.push(at(1, command(401, &[1])));
                    commands.push(at(2, self.text(VALUE, text)));
                    commands.push(at(1, command(499, &[])));
                }
            }
            if let Some(code) = self.flash {
                commands.push(at(1, command(111, &[1, KEY, code, 2])));
                commands.push(at(1, command(401, &[1])));
                commands.push(at(2, self.text(VALUE, "!")));
                commands.push(at(1, command(499, &[])));
            }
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
                if self.tint {
                    let last = ROWS_AT + self.rows.len() as i32 - 1;
                    commands.push(at(2, command(290, &[16, 0, ROWS_AT, last, 0, 0, 0])));
                    let this = ROWS_AT + row as i32;
                    commands.push(at(2, command(290, &[16, 0, this, this, 100, 0, 0])));
                }
                if self.dim {
                    for other in 0..self.rows.len() {
                        let opacity = if other == row { 255 } else { 100 };
                        let dim = [
                            1,
                            ROWS_AT + other as i32,
                            0,
                            SAME,
                            SAME,
                            SAME,
                            opacity,
                            SAME,
                            SAME,
                        ];
                        commands.push(at(2, command(150, &dim)));
                    }
                }
                if !self.bar {
                    place.clear();
                }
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
                if !place.is_empty() {
                    commands.push(at(2, command(150, &place)));
                }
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
            if self.bar {
                commands.push(at(2, command(150, &[2, BAR, 0, 0])));
            }
            commands.push(at(2, command(171, &[])));
            commands.push(at(1, command(499, &[])));
            commands.push(command(498, &[]));
            commands
        }

        /// Shows `text` as the value picture.
        fn text(&self, id: i32, text: &str) -> EventCommand {
            EventCommand {
                str_args: vec![WolfString::new(text)],
                ..command(150, &[0x1020, id, 0, 0, 0, 1, 255, 100, 100, 100, 0])
            }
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
        // Only the discovery's were spent: the screen left alone and the four directions.
        assert_eq!(result.probes(), 5);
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
        assert_eq!(reason, ProbeFailure::NoRowSetApart);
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

    /// The row window a selection marks.
    fn row_window(row: i32) -> i32 {
        ROWS_AT + row
    }

    fn found_cursor(result: &ProbeResult) -> ProbeCursor {
        match result {
            ProbeResult::Found { cursor, .. } => *cursor,
            other => panic!("expected a path, got {other:?}"),
        }
    }

    #[test]
    fn a_row_tinted_by_a_colour_effect_is_the_cursor_though_nothing_moves() {
        let screen = Screen::tinted(5);
        let result = probe(&screen, (40, 11 + 36), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down; 3]);
        let cursor = found_cursor(&result);
        assert_eq!(cursor.picture, row_window(3));
        assert_eq!(cursor.at, (40, 11 + 36));
        // The first row is the one the screen starts on.
        let result = probe(&screen, (40, 11), ProbeBudget::default());
        assert!(
            matches!(result, ProbeResult::AlreadyThere { .. }),
            "{result:?}"
        );
    }

    #[test]
    fn a_row_set_apart_by_its_opacity_is_the_cursor_too() {
        let screen = Screen {
            bar: false,
            dim: true,
            ..Screen::new(4)
        };
        let result = probe(&screen, (40, 11 + 24), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down; 2]);
        assert_eq!(found_cursor(&result).picture, row_window(2));
    }

    #[test]
    fn a_picture_that_changes_with_no_key_is_left_out() {
        // An animated window of the rows' size would be the odd one out if it were compared.
        let screen = Screen {
            anim: true,
            ..Screen::tinted(5)
        };
        let result = probe(&screen, (40, 11 + 24), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down; 2]);
        assert_eq!(found_cursor(&result).picture, row_window(2));
        // And beside a moving bar.
        let screen = Screen {
            anim: true,
            ..Screen::new(5)
        };
        let result = probe(&screen, (40, 11 + 12), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down]);
    }

    #[test]
    fn a_key_that_changes_a_value_in_place_is_never_pressed() {
        let screen = Screen {
            values: true,
            ..Screen::tinted(5)
        };
        let (runner, player, map, tileset) = screen.runner();
        let world = MapCollision::new(&map, &tileset);
        let mut explorer =
            Explorer::start(&runner, &player, &[], &world, None, ProbeBudget::for_map())
                .expect("the rows are a cursor");
        assert_eq!(explorer.keys(), [Swipe::Up, Swipe::Down]);
        assert_eq!(explorer.step(&[], &world, u32::MAX), Explored::Complete);
        assert_eq!(explorer.positions(), 5);
        // The path to a row uses only the vertical keys.
        let result = probe(&screen, (40, 11 + 48), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down; 4]);
    }

    #[test]
    fn a_screen_whose_vertical_keys_select_nothing_is_unsupported() {
        // Left and Right change the value; Up and Down do nothing at all: a value screen, which
        // the probe presses nothing on.
        let screen = Screen {
            next: |row, _, _| row,
            values: true,
            ..Screen::tinted(3)
        };
        let result = probe(&screen, (40, 35), ProbeBudget::default());
        let ProbeResult::NotFound { reason, .. } = result else {
            panic!("{result:?}")
        };
        assert_eq!(reason, ProbeFailure::ValueScreen);
    }

    #[test]
    fn beside_a_tinted_row_the_moving_bar_is_the_cursor() {
        let screen = Screen {
            tint: true,
            ..Screen::new(4)
        };
        let result = probe(&screen, (40, 35), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down; 2]);
        assert_eq!(found_cursor(&result).picture, BAR);
    }

    #[test]
    fn a_two_row_screen_marked_by_opacity_alone_is_selected_by_tap() {
        let screen = Screen {
            bar: false,
            dim: true,
            ..Screen::new(2)
        };
        let result = probe(&screen, (40, 23), ProbeBudget::default());
        assert_eq!(found_keys(&result), [Swipe::Down]);
        assert_eq!(found_cursor(&result).picture, row_window(1));
    }

    /// A one-row screen the four directions leave as it is.
    fn one_entry() -> Screen {
        Screen {
            next: |row, _, _| row,
            ..Screen::new(1)
        }
    }

    fn failure(result: ProbeResult) -> ProbeFailure {
        match result {
            ProbeResult::NotFound { reason, .. } => reason,
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn a_screen_the_four_directions_leave_alone_has_nothing_to_choose() {
        // Wherever the tap is: the screen has no cursor to put anywhere.
        for tap in [(40, 11), (300, 200)] {
            let result = probe(&one_entry(), tap, ProbeBudget::default());
            assert_eq!(failure(result), ProbeFailure::NothingToChoose, "{tap:?}");
        }
    }

    #[test]
    fn the_screens_own_animation_does_not_make_something_to_choose() {
        let screen = Screen {
            anim: true,
            ..one_entry()
        };
        let result = probe(&screen, (40, 11), ProbeBudget::default());
        assert_eq!(failure(result), ProbeFailure::NothingToChoose);
    }

    #[test]
    fn a_picture_a_key_changes_is_not_nothing_to_choose() {
        // Each direction alone changes a text: the screen answers a key, so a tap is not safe to
        // make a Confirm of.
        for code in [8, 2, 4, 6] {
            let screen = Screen {
                flash: Some(code),
                ..one_entry()
            };
            let result = probe(&screen, (40, 11), ProbeBudget::default());
            assert_ne!(failure(result), ProbeFailure::NothingToChoose, "key {code}");
        }
    }

    #[test]
    fn a_screen_with_a_cursor_to_move_is_not_nothing_to_choose() {
        for screen in [Screen::new(3), Screen::tinted(3)] {
            let result = probe(&screen, (300, 200), ProbeBudget::default());
            assert!(
                !matches!(
                    result,
                    ProbeResult::NotFound {
                        reason: ProbeFailure::NothingToChoose,
                        ..
                    }
                ),
                "{result:?}"
            );
        }
    }

    #[test]
    fn the_map_reaches_every_row_and_the_paths_between_them_are_the_shortest() {
        let screen = Screen {
            next: wrap_around,
            ..Screen::tinted(5)
        };
        let (runner, player, map, tileset) = screen.runner();
        let world = MapCollision::new(&map, &tileset);
        let mut explorer =
            Explorer::start(&runner, &player, &[], &world, None, ProbeBudget::for_map())
                .expect("a cursor");
        assert_eq!(explorer.step(&[], &world, u32::MAX), Explored::Complete);
        let map = explorer.into_map();
        assert!(map.is_complete());
        assert_eq!(map.len(), 5);
        let row = |at: i32| map.node_at((40, 11 + 12 * at)).expect("a row");
        // Every row's node holds its own window and its place.
        for at in 0..5 {
            assert_eq!(map.seat(row(at)).cursor.picture, row_window(at));
        }
        // Both ways, round the wrap: the other way is one press, not four.
        assert_eq!(map.path(row(0), row(4)), Some(vec![Swipe::Up]));
        assert_eq!(map.path(row(4), row(0)), Some(vec![Swipe::Down]));
        assert_eq!(map.path(row(0), row(2)), Some(vec![Swipe::Down; 2]));
        assert_eq!(map.path(row(3), row(1)), Some(vec![Swipe::Up; 2]));
        assert_eq!(map.path(row(2), row(2)), Some(vec![]));
        // A point on no row.
        assert_eq!(map.node_at((300, 200)), None);
    }

    #[test]
    fn a_map_that_runs_out_of_probes_says_it_is_not_complete() {
        let screen = Screen::tinted(8);
        let (runner, player, map, tileset) = screen.runner();
        let world = MapCollision::new(&map, &tileset);
        let budget = ProbeBudget {
            max_probes: 14,
            ..ProbeBudget::for_map()
        };
        let mut explorer =
            Explorer::start(&runner, &player, &[], &world, None, budget).expect("a cursor");
        assert_eq!(explorer.step(&[], &world, u32::MAX), Explored::OutOfBudget);
        assert!(!explorer.is_complete());
        let map = explorer.into_map();
        assert!(!map.is_complete());
        assert!(map.len() < 8);
    }

    #[test]
    fn every_position_of_a_map_cut_short_has_a_path_to_every_other() {
        // The depth cuts the list: the deepest row's keys are never tried.
        let screen = Screen::tinted(8);
        let (runner, player, map, tileset) = screen.runner();
        let world = MapCollision::new(&map, &tileset);
        let budget = ProbeBudget {
            max_depth: 4,
            ..ProbeBudget::for_map()
        };
        let mut explorer =
            Explorer::start(&runner, &player, &[], &world, None, budget).expect("a cursor");
        assert_eq!(explorer.step(&[], &world, u32::MAX), Explored::OutOfBudget);
        assert_eq!(
            explorer.path(4, 0),
            None,
            "no key was tried on the last row"
        );
        let map = explorer.into_map();
        assert!(!map.is_complete());
        assert_eq!(map.len(), 5);
        let row = |at: i32| map.node_at((40, 11 + 12 * at)).expect("a row");
        assert_eq!(map.path(row(4), row(0)), Some(vec![Swipe::Up; 4]));
        assert_eq!(map.path(row(4), row(2)), Some(vec![Swipe::Up; 2]));
        assert_eq!(map.path(row(1), row(4)), Some(vec![Swipe::Down; 3]));
    }

    #[test]
    fn the_map_is_built_a_few_probes_at_a_time() {
        let screen = Screen::tinted(6);
        let (runner, player, map, tileset) = screen.runner();
        let world = MapCollision::new(&map, &tileset);
        let mut explorer =
            Explorer::start(&runner, &player, &[], &world, None, ProbeBudget::for_map())
                .expect("a cursor");
        let before = explorer.spent().0;
        assert_eq!(explorer.step(&[], &world, 3), Explored::More);
        assert_eq!(explorer.spent().0, before + 3);
        let mut calls = 0;
        while explorer.step(&[], &world, 3) == Explored::More {
            calls += 1;
            assert!(calls < 100);
        }
        assert!(explorer.is_complete());
    }

    #[test]
    fn the_probe_never_changes_the_game_on_a_row_marked_screen() {
        // `probe` asserts the runner and the hero are unchanged afterwards.
        let _ = probe(&Screen::tinted(4), (40, 35), ProbeBudget::default());
        let _ = probe(
            &Screen {
                values: true,
                anim: true,
                ..Screen::tinted(4)
            },
            (40, 11 + 36),
            ProbeBudget::default(),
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
