//! `<<FIND_PATH_DIR{4|8}…>>`, the path search of Game.exe 3.733 (string-op
//! block, spec `native_click_move_trace.md` section 7).
//!
//! This is a forward best-first search over a static edge-mask grid
//! with **no closed set**, the cost 100 / 101 per step, a hand-copied binary
//! heap whose tie-breaks decide between equally long paths, and a pop budget
//! (`/EXE=`). It must not be "improved": the results are reproduced as the
//! executable gives them. Auto Move plans with the same search
//! ([`crate::character_path`]).
//!
//! `/XY=n` and `/XYN=name` store the path in an XY array
//! ([`crate::xy_array`]): [`run_find_path_xy`] gives it with the answer.
//!
//! Left out (the sample game never uses them): `/TIME`, `/STEP` (no debug
//! text), the loop-override border rebuild (the effective loop flags are the
//! command's, or the map's when it names none) and `<<XY_FIND_PATH_DIR`. Each
//! logs a warning instead of failing silently.

use crate::collision::UnitTiles;
use crate::interpreter::parse_leading_int;
use crate::map_info::MapInfo;
use crate::system_info::{FIND_PATH_LOOP_VERSION, LATEST_ADJUSTED_VERSION};
use crate::xy_array::{XyPath, XyTarget};

/// The command's name, 15 bytes.
pub const PREFIX: &str = "<<FIND_PATH_DIR";
/// The sibling command, read like [`PREFIX`]'s.
pub const XY_PREFIX: &str = "<<XY_FIND_PATH_DIR";

/// The answer when no path exists.
const NO_PATH: &str = "<<NoPath>>";
/// The answer when the pop budget ran out.
const TOO_FAR: &str = "<<NoPath/TooFar>>";
/// The answer when the static grid cannot be built.
const MAKING_PATH_DATA: &str = "<<CONTINUE>> Making Path Data";
/// `/EXE=` omitted or -1 (`0x2710`).
const DEFAULT_POP_LIMIT: i64 = 10_000;
/// The obstacle value of a cell two entities claim.
const CONTESTED: i32 = 0x7fff_ffff;
/// `/MOVE_EV=` omitted: no event blocking.
const NO_MOVER: i32 = -999;
/// The hero as `/MOVE_EV=` names it.
pub(crate) const HERO: i32 = -2;
/// The lowest `/MOVE_EV=` that builds the obstacle table.
const LOWEST_TABLE_MOVER: i32 = -7;

/// What the search reads of the map: its size and the half-tile test of the
/// map object.
pub trait PathTiles {
    /// Width and height in tiles.
    fn size(&self) -> (i32, i32);

    /// Whether a character at half position `(x, y)` may cross toward numpad
    /// direction `dir` (10: none) with `units` per step, see
    /// [`UnitTiles::tiles_open`]. `loops` are the axes that wrap.
    fn tile_open(
        &self,
        x: i32,
        y: i32,
        dir: i32,
        units: i32,
        full_hitbox: bool,
        loops: (bool, bool),
    ) -> bool;
}

impl PathTiles for UnitTiles<'_> {
    fn size(&self) -> (i32, i32) {
        self.size
    }

    fn tile_open(
        &self,
        x: i32,
        y: i32,
        dir: i32,
        units: i32,
        full_hitbox: bool,
        loops: (bool, bool),
    ) -> bool {
        self.tiles_open(x, y, dir, units, full_hitbox, loops)
    }
}

/// A character that can block the search (Game.exe's entity table
/// spec 7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entity {
    /// The map event's ID; [`HERO`] for the hero.
    pub id: i32,
    /// Position in half tiles.
    pub half: (i32, i32),
    /// Erased or without a page: it takes no cells.
    pub hidden: bool,
    pub pass_through: bool,
    /// Shows a graphic (a sheet or a tile). The hero as mover ignores the
    /// events that do not.
    pub has_graphic: bool,
    /// "1x1 Hitbox" (the hero keeps its own flag for it).
    pub full_hitbox: bool,
    /// The pixels the character stands right of its position (the hero keeps
    /// its own value); route command 53 rounds its target up by it.
    pub fraction: i32,
}

impl Entity {
    /// The hero and the map events of `map`, in Game.exe's order (the hero
    /// first, then the events as the map lists them).
    pub fn of_map(map: &MapInfo) -> Vec<Self> {
        let hero = Self {
            id: HERO,
            half: (map.hero.position.x, map.hero.position.y),
            hidden: false,
            pass_through: false,
            has_graphic: true,
            full_hitbox: map.hero_full_hitbox,
            // The map snapshot carries no pixel offsets.
            fraction: 0,
        };
        let events = map.events.iter().enumerate().map(|(i, event)| {
            let info = event.event.as_ref();
            let look = map.looks.get(i);
            let options = look.map_or(0, |look| look.options);
            Self {
                id: info.map_or(-1, |info| i32::try_from(info.id).unwrap_or(-1)),
                half: (event.position.x, event.position.y),
                // An event without a page is not on the map. The trace does
                // not say how Game.exe treats it for movers other than the
                // hero; it is left out, as it is for the hero.
                hidden: info.is_none_or(|info| info.erased || info.page.is_none()),
                pass_through: options & wolf_parsers::map::page_options::PASS_THROUGH != 0,
                // `solid` is "graphic and not pass-through and not erased".
                has_graphic: event.solid
                    || map.graphics.get(i).is_some_and(|sheet| !sheet.is_empty()),
                full_hitbox: options & wolf_parsers::map::page_options::HITBOX_1X1 != 0,
                fraction: 0,
            }
        });
        std::iter::once(hero).chain(events).collect()
    }
}

/// Runs the command in `text` (which starts with [`PREFIX`]) on the map and
/// returns its answer, which replaces the text. `this_event` is the map event
/// running the command, for `/MOVE_EV=-1`; `map_loop` the map's own loop
/// setting, for a command that names none.
///
/// `None` when the map has no tileset the half-tile tests can read. The
/// answer is empty for a command that does not parse.
pub fn run_find_path(
    text: &str,
    tiles: Option<&dyn PathTiles>,
    entities: &[Entity],
    this_event: Option<u32>,
    map_loop: (bool, bool),
) -> String {
    run_find_path_xy(
        text,
        tiles,
        entities,
        this_event,
        map_loop,
        LATEST_ADJUSTED_VERSION,
    )
    .answer
}

/// What a `FIND_PATH_DIR` command gives: its answer, and the path for the
/// XY array it names (`/XY=`, `/XYN=`), if it names one and a path was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundPath {
    pub answer: String,
    pub xy: Option<XyPath>,
}

impl FoundPath {
    fn answer(answer: impl Into<String>) -> Self {
        Self {
            answer: answer.into(),
            xy: None,
        }
    }
}

/// [`run_find_path`], also giving the path for the XY array the command
/// names. The array holds the whole path, not the part `/LEN=` cuts off the
/// answer.
pub fn run_find_path_xy(
    text: &str,
    tiles: Option<&dyn PathTiles>,
    entities: &[Entity],
    this_event: Option<u32>,
    map_loop: (bool, bool),
    adjusted_version: i32,
) -> FoundPath {
    let Some(request) = Request::parse(text, map_loop, adjusted_version) else {
        return FoundPath::answer("");
    };
    request.warn_unsupported(text);
    let Some(tiles) = tiles else {
        log::warn!("FIND_PATH_DIR needs the map's tileset; it has none");
        return FoundPath::answer(MAKING_PATH_DATA);
    };
    let (width, height) = tiles.size();
    if width <= 0 || height <= 0 {
        return FoundPath::answer(MAKING_PATH_DATA);
    }
    let mover = match request.move_ev {
        -1 => this_event
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(-1),
        other => other,
    };
    search(&request, tiles, entities, mover)
}

/// The parsed command (spec 7.1).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Request {
    eight_directions: bool,
    v2: bool,
    loops: (bool, bool),
    start: (i32, i32),
    goal: (i32, i32),
    positions: bool,
    /// The XY array to store the path in (`/XY=`, else `/XYN=`).
    xy: Option<XyTarget>,
    move_ev: i32,
    len: i32,
    exe: i32,
    unsupported: Vec<&'static str>,
}

impl Request {
    /// `<<FIND_PATH_DIR{4|8}[/v2][/NO_LOOP|/LOOP_X|/LOOP_Y|/LOOP_XY]/SX=a/SY=b/EX=c/EY=d[…]>>`.
    /// `None` when the direction count is not 4 or 8 or a required key is
    /// missing. Without any of the loop keys the search follows `map_loop`
    /// from Ver 3.730 on ([`FIND_PATH_LOOP_VERSION`]); a game adjusted to an
    /// older version never loops by default.
    fn parse(text: &str, map_loop: (bool, bool), adjusted_version: i32) -> Option<Self> {
        let rest = text
            .strip_prefix(PREFIX)
            .or_else(|| text.strip_prefix(XY_PREFIX))?;
        let eight_directions = match parse_leading_int(rest) {
            4 => false,
            8 => true,
            _ => return None,
        };
        let value = |key: &str| {
            rest.find(key)
                .map(|at| parse_leading_int(&rest[at + key.len()..]))
        };
        let start = (value("/SX=")?, value("/SY=")?);
        let goal = (value("/EX=")?, value("/EY=")?);
        // `/LOOP_X` is a prefix of `/LOOP_XY`.
        let loops = if rest.contains("/LOOP_XY") {
            (true, true)
        } else if rest.contains("/LOOP_X") {
            (true, false)
        } else if rest.contains("/LOOP_Y") {
            (false, true)
        } else if rest.contains("/NO_LOOP") {
            (false, false)
        } else if adjusted_version >= FIND_PATH_LOOP_VERSION {
            map_loop
        } else {
            (false, false)
        };
        let unsupported = ["/TIME", "/STEP"]
            .into_iter()
            .filter(|key| rest.contains(key))
            .collect();
        Some(Self {
            eight_directions,
            v2: rest.contains("/v2"),
            loops,
            start,
            goal,
            positions: rest.contains("/POS"),
            xy: xy_target(rest),
            move_ev: value("/MOVE_EV=").unwrap_or(NO_MOVER),
            len: value("/LEN=").unwrap_or(0),
            exe: value("/EXE=").unwrap_or(-1),
            unsupported,
        })
    }

    fn warn_unsupported(&self, text: &str) {
        if !self.unsupported.is_empty() {
            log::warn!(
                "FIND_PATH_DIR option(s) {:?} are not implemented and are ignored: {text}",
                self.unsupported
            );
        }
    }

    /// The pop budget (`/EXE=`, -1 or omitted: 10000; another negative
    /// number: unbounded, as a counter that never reaches 0).
    fn pop_limit(&self) -> i64 {
        match self.exe {
            -1 => DEFAULT_POP_LIMIT,
            exe if exe < -1 => i64::MAX,
            exe => i64::from(exe),
        }
    }
}

/// The array a command's options name: `/XY=` and its number, else `/XYN=`
/// and its name, which ends at the next `/` or at the closing `>>`. A number
/// that is no whole non-negative number, or an empty name, names none.
fn xy_target(options: &str) -> Option<XyTarget> {
    let after = |key: &str| options.find(key).map(|at| &options[at + key.len()..]);
    let numbered = after("/XY=").and_then(|text| {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        text[..digits].parse().ok().map(XyTarget::Numeric)
    });
    numbered.or_else(|| {
        let text = after("/XYN=")?;
        let end = text.find(['/', '>']).unwrap_or(text.len());
        let name = &text[..end];
        (!name.is_empty()).then(|| XyTarget::Named(name.to_owned()))
    })
}

/// `value + size` until non-negative, then `% size` (spec 7.1).
fn wrap_into(value: i32, size: i32) -> i32 {
    let mut value = i64::from(value);
    let size = i64::from(size);
    if value < 0 {
        value += size * ((-value + size - 1) / size);
    }
    i32::try_from(value % size).unwrap_or(0)
}

/// Column-major node index (spec 7.6).
fn node_index(x: i32, y: i32, height: i32) -> usize {
    usize::try_from(i64::from(x) * i64::from(height) + i64::from(y)).unwrap_or(usize::MAX)
}

fn search(request: &Request, tiles: &dyn PathTiles, entities: &[Entity], mover: i32) -> FoundPath {
    let query = Query {
        eight: request.eight_directions,
        v2: request.v2,
        loops: request.loops,
        start: request.start,
        goal: request.goal,
        pop_limit: request.pop_limit(),
    };
    match solve(&query, tiles, entities, mover) {
        Answer::Path(path) => FoundPath {
            answer: render(&path, request, tiles.size()),
            xy: request.xy.clone().map(|target| XyPath {
                target,
                steps: step_values(&path, request, tiles.size()),
            }),
        },
        Answer::NoPath => FoundPath::answer(NO_PATH),
        Answer::TooFar => FoundPath::answer(TOO_FAR),
    }
}

/// One run of the shared search as its callers
/// set it up: `FIND_PATH_DIR` and the character path API
/// ([`crate::character_path`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Query {
    pub eight: bool,
    /// Refuses a blocked destination instead of opening it (spec 7.3).
    pub v2: bool,
    pub loops: (bool, bool),
    pub start: (i32, i32),
    pub goal: (i32, i32),
    /// Pops allowed before the search gives up.
    pub pop_limit: i64,
}

/// What the search found (spec 7.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Answer {
    /// The tiles from the start to the goal, both included.
    Path(Vec<(i32, i32)>),
    NoPath,
    /// The pop budget ran out first.
    TooFar,
}

/// Runs `query` on `tiles` with the obstacle table of `entities` for the
/// character `mover` (a map event's ID, [`HERO`], or one below
/// [`LOWEST_TABLE_MOVER`] for none).
pub(crate) fn solve(
    query: &Query,
    tiles: &dyn PathTiles,
    entities: &[Entity],
    mover: i32,
) -> Answer {
    let (width, height) = tiles.size();
    if width <= 0 || height <= 0 {
        return Answer::NoPath;
    }
    let loops = query.loops;
    let mut grid = StaticGrid::build(tiles, loops);

    // v2 tests the destination before wrapping; the other mode after, and
    // opens it when refused (spec 7.3).
    let blocked_destination = |x: i32, y: i32| {
        !tiles.tile_open(x.wrapping_mul(2), y.wrapping_mul(2), 10, 0, false, loops)
    };
    if query.v2 && blocked_destination(query.goal.0, query.goal.1) {
        return Answer::NoPath;
    }
    let start = (
        wrap_into(query.start.0, width),
        wrap_into(query.start.1, height),
    );
    let goal = (
        wrap_into(query.goal.0, width),
        wrap_into(query.goal.1, height),
    );
    if !query.v2 && blocked_destination(goal.0, goal.1) {
        grid.open_destination(goal);
    }

    let obstacles = (mover >= LOWEST_TABLE_MOVER)
        .then(|| ObstacleTable::build(entities, mover, (width, height), goal));
    // The table is consulted only for the hero and the map events.
    let consulted = obstacles.as_ref().filter(|_| mover >= HERO);

    let outcome = Search {
        grid: &grid,
        size: (width, height),
        loops,
        eight: query.eight,
        obstacles: consulted,
    }
    .run(start, goal, query.pop_limit);

    // Spec 7.7.
    if !outcome.found && outcome.open_empty {
        return Answer::NoPath;
    }
    if i64::from(outcome.pops) >= query.pop_limit {
        return Answer::TooFar;
    }
    if !outcome.found {
        return Answer::NoPath;
    }
    Answer::Path(outcome.path)
}

/// The edge-mask grid, one byte per tile, column-major (spec 7.4): bit `i` of
/// the 8-direction order (up, up-right, right, down-right, down, down-left,
/// left, up-left) says the tile may be left toward it.
struct StaticGrid {
    masks: Vec<u8>,
    size: (i32, i32),
    loops: (bool, bool),
}

const UP: u8 = 0x01;
const UP_RIGHT: u8 = 0x02;
const RIGHT: u8 = 0x04;
const DOWN_RIGHT: u8 = 0x08;
const DOWN: u8 = 0x10;
const DOWN_LEFT: u8 = 0x20;
const LEFT: u8 = 0x40;
const UP_LEFT: u8 = 0x80;

impl StaticGrid {
    fn build(tiles: &dyn PathTiles, loops: (bool, bool)) -> Self {
        let size = tiles.size();
        let (width, height) = size;
        // Per tile: which edges the half-tile test lets a character cross.
        let mut edges = vec![0u8; node_index(width, 0, height)];
        for x in 0..width {
            for y in 0..height {
                let open = |dir| tiles.tile_open(x * 2, y * 2, dir, 2, true, loops);
                let mut flags = 0;
                if open(8) {
                    flags |= UP;
                }
                if open(4) {
                    flags |= LEFT;
                }
                if open(6) {
                    flags |= RIGHT;
                }
                if open(2) {
                    flags |= DOWN;
                }
                edges[node_index(x, y, height)] = flags;
            }
        }
        // wraps on a looping axis, nothing outside the map.
        let edge = |x: i32, y: i32| -> u8 {
            let x = if loops.0 { x.rem_euclid(width) } else { x };
            let y = if loops.1 { y.rem_euclid(height) } else { y };
            if (0..width).contains(&x) && (0..height).contains(&y) {
                edges[node_index(x, y, height)]
            } else {
                0
            }
        };
        let mut masks = vec![0u8; edges.len()];
        for x in 0..width {
            for y in 0..height {
                let here = edge(x, y);
                let mut mask = 0;
                if here & UP != 0 && edge(x, y - 1) & DOWN != 0 {
                    mask |= UP;
                }
                if here & RIGHT != 0 && edge(x + 1, y) & LEFT != 0 {
                    mask |= RIGHT;
                }
                if here & DOWN != 0 && edge(x, y + 1) & UP != 0 {
                    mask |= DOWN;
                }
                if here & LEFT != 0 && edge(x - 1, y) & RIGHT != 0 {
                    mask |= LEFT;
                }
                let orthogonal = mask;
                let both = |a: u8, b: u8| orthogonal & a != 0 && orthogonal & b != 0;
                if both(UP, LEFT)
                    && edge(x - 1, y) & UP != 0
                    && edge(x - 1, y - 1) & DOWN != 0
                    && edge(x, y - 1) & LEFT != 0
                    && edge(x - 1, y - 1) & RIGHT != 0
                {
                    mask |= UP_LEFT;
                }
                if both(UP, RIGHT)
                    && edge(x + 1, y) & UP != 0
                    && edge(x + 1, y - 1) & DOWN != 0
                    && edge(x, y - 1) & RIGHT != 0
                    && edge(x + 1, y - 1) & LEFT != 0
                {
                    mask |= UP_RIGHT;
                }
                if both(DOWN, LEFT)
                    && edge(x - 1, y) & DOWN != 0
                    && edge(x - 1, y + 1) & UP != 0
                    && edge(x, y + 1) & LEFT != 0
                    && edge(x - 1, y + 1) & RIGHT != 0
                {
                    mask |= DOWN_LEFT;
                }
                if both(DOWN, RIGHT)
                    && edge(x + 1, y) & DOWN != 0
                    && edge(x + 1, y + 1) & UP != 0
                    && edge(x, y + 1) & RIGHT != 0
                    && edge(x + 1, y + 1) & LEFT != 0
                {
                    mask |= DOWN_RIGHT;
                }
                masks[node_index(x, y, height)] = mask;
            }
        }
        Self { masks, size, loops }
    }

    /// The tile at `(x, y)`, wrapped on a looping axis, `None` outside.
    fn cell(&self, x: i32, y: i32) -> Option<usize> {
        let (width, height) = self.size;
        let x = if self.loops.0 { x.rem_euclid(width) } else { x };
        let y = if self.loops.1 {
            y.rem_euclid(height)
        } else {
            y
        };
        ((0..width).contains(&x) && (0..height).contains(&y)).then(|| node_index(x, y, height))
    }

    /// The non-`/v2` rule for a destination the half-tile test refuses:
    /// its mask becomes `0xFF`, and each neighbour
    /// gains the bit that enters it, but only if the neighbour already has an
    /// exit.
    fn open_destination(&mut self, (x, y): (i32, i32)) {
        if let Some(cell) = self.cell(x, y) {
            self.masks[cell] = 0xFF;
        }
        for (nx, ny, bit) in [
            (x - 1, y, RIGHT),
            (x + 1, y, LEFT),
            (x, y - 1, DOWN),
            (x, y + 1, UP),
        ] {
            if let Some(cell) = self.cell(nx, ny)
                && self.masks[cell] != 0
            {
                self.masks[cell] |= bit;
            }
        }
    }
}

/// The entity obstacle table (spec 7.5), one `i32` per tile, column-major.
pub(crate) struct ObstacleTable {
    cells: Vec<i32>,
    height: i32,
}

impl ObstacleTable {
    pub(crate) fn build(
        entities: &[Entity],
        mover: i32,
        (width, height): (i32, i32),
        goal: (i32, i32),
    ) -> Self {
        let mut table = Self {
            cells: vec![0; node_index(width, 0, height)],
            height,
        };
        for entity in entities {
            let blocks = !entity.hidden
                && !entity.pass_through
                && (mover != HERO || entity.id == HERO || entity.has_graphic);
            if !blocks {
                continue;
            }
            let claim = entity.id.wrapping_add(10);
            for (x, y) in footprint(entity) {
                if let Some(cell) = table.cell(x, y, width) {
                    table.cells[cell] = if table.cells[cell] == 0 {
                        claim
                    } else {
                        CONTESTED
                    };
                }
            }
        }
        // The mover's own cells are free.
        if let Some(entity) = entities.iter().find(|entity| entity.id == mover) {
            let own = entity.id.wrapping_add(10);
            for (x, y) in footprint(entity) {
                if let Some(cell) = table.cell(x, y, width)
                    && table.cells[cell] == own
                {
                    table.cells[cell] = 0;
                }
            }
        }
        // A path may end on a tile an NPC holds: the 2x2 block at the goal
        // loses the cells that carry the goal's own value.
        if let Some(held) = table.cell(goal.0, goal.1, width).map(|c| table.cells[c])
            && held != 0
        {
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                if let Some(cell) = table.cell(goal.0 + dx, goal.1 + dy, width)
                    && table.cells[cell] == held
                {
                    table.cells[cell] = 0;
                }
            }
        }
        table
    }

    fn cell(&self, x: i32, y: i32, width: i32) -> Option<usize> {
        ((0..width).contains(&x) && (0..self.height).contains(&y))
            .then(|| node_index(x, y, self.height))
    }

    /// Whether a character holds tile `(x, y)`; off the map, nobody does.
    pub(crate) fn blocks(&self, x: i32, y: i32) -> bool {
        (0..self.height).contains(&y)
            && self
                .cells
                .get(node_index(x, y, self.height))
                .is_some_and(|&value| value >= 1)
    }
}

/// The tiles an entity holds (spec 7.5): two wide when its half x is odd; at
/// an odd half y, one row below it with the standard hitbox and two rows with
/// the 1x1 hitbox; one row at an even half y.
pub(crate) fn footprint(entity: &Entity) -> impl Iterator<Item = (i32, i32)> + use<> {
    let (half_x, half_y) = entity.half;
    let columns = if half_x % 2 != 0 { 2 } else { 1 };
    let x = half_x.div_euclid(2);
    let (y, rows) = if half_y % 2 == 0 {
        (half_y.div_euclid(2), 1)
    } else if entity.full_hitbox {
        (half_y.div_euclid(2), 2)
    } else {
        ((half_y + 1).div_euclid(2), 1)
    };
    (0..columns).flat_map(move |dx| (0..rows).map(move |dy| (x + dx, y + dy)))
}

/// What the run left behind (spec 7.6, 7.7).
struct Outcome {
    found: bool,
    open_empty: bool,
    pops: u32,
    /// The tiles from the start to the goal, when found.
    path: Vec<(i32, i32)>,
}

struct Search<'a> {
    grid: &'a StaticGrid,
    size: (i32, i32),
    loops: (bool, bool),
    eight: bool,
    obstacles: Option<&'a ObstacleTable>,
}

/// `(dx, dy, permission bit)` of the 8-direction order.
const EIGHT: [(i32, i32, u8); 8] = [
    (0, -1, UP),
    (1, -1, UP_RIGHT),
    (1, 0, RIGHT),
    (1, 1, DOWN_RIGHT),
    (0, 1, DOWN),
    (-1, 1, DOWN_LEFT),
    (-1, 0, LEFT),
    (-1, -1, UP_LEFT),
];
/// The 4-direction order.
const FOUR: [(i32, i32, u8); 4] = [(0, -1, UP), (1, 0, RIGHT), (0, 1, DOWN), (-1, 0, LEFT)];

const UNREACHED: i64 = i64::MAX;
const NO_PARENT: usize = usize::MAX;

impl Search<'_> {
    /// The search's distance estimate.
    fn heuristic(&self, (x, y): (i32, i32), (goal_x, goal_y): (i32, i32)) -> i64 {
        let axis = |from: i32, to: i32, size: i32, looped: bool| {
            let distance = i64::from(from.abs_diff(to));
            let around = i64::from(size) - distance;
            if looped && around <= distance {
                around
            } else {
                distance
            }
        };
        let dx = axis(x, goal_x, self.size.0, self.loops.0);
        let dy = axis(y, goal_y, self.size.1, self.loops.1);
        if self.eight {
            dx * dx + dy * dy
        } else {
            dx + dy
        }
    }

    /// forward search, at most `limit` pops.
    fn run(&self, start: (i32, i32), goal: (i32, i32), limit: i64) -> Outcome {
        let (width, height) = self.size;
        let nodes = node_index(width, 0, height);
        let mut g = vec![UNREACHED; nodes];
        let mut parent = vec![NO_PARENT; nodes];
        let mut open = Heap::default();
        let goal_index = node_index(goal.0, goal.1, height);
        let start_index = node_index(start.0, start.1, height);
        g[start_index] = 0;
        open.push(Entry {
            x: start.0,
            y: start.1,
            key: self.heuristic(start, goal),
        });
        let directions: &[(i32, i32, u8)] = if self.eight { &EIGHT } else { &FOUR };
        let mut pops = 0u32;
        let mut found = false;
        let mut budget = limit;
        // `maxPops--` then the empty test: at most `limit` iterations.
        while budget > 0 {
            budget -= 1;
            let Some(node) = open.pop() else {
                break;
            };
            pops += 1;
            let index = node_index(node.x, node.y, height);
            if index == goal_index {
                found = true;
                break;
            }
            let permissions = self.grid.masks[index];
            for &(dx, dy, bit) in directions {
                if permissions & bit == 0 {
                    continue;
                }
                let Some((nx, ny)) = self.neighbour(node.x + dx, node.y + dy) else {
                    continue;
                };
                if let Some(table) = self.obstacles
                    && (table.blocks(nx, ny)
                        || (dx != 0
                            && dy != 0
                            && (table.blocks(nx, node.y) || table.blocks(node.x, ny))))
                {
                    continue;
                }
                let cost = if dx != 0 && dy != 0 { 101 } else { 100 };
                let new_g = g[index] + cost;
                let neighbour = node_index(nx, ny, height);
                if new_g < g[neighbour] {
                    g[neighbour] = new_g;
                    parent[neighbour] = index;
                    open.push(Entry {
                        x: nx,
                        y: ny,
                        key: self.heuristic((nx, ny), goal) + new_g,
                    });
                }
            }
        }
        let path = if found {
            self.walk_back(&parent, goal_index)
        } else {
            Vec::new()
        };
        Outcome {
            found,
            open_empty: open.is_empty(),
            pops,
            path,
        }
    }

    /// The neighbour at raw `(x, y)`: a looping axis wraps one step, the
    /// others must stay on the map.
    fn neighbour(&self, x: i32, y: i32) -> Option<(i32, i32)> {
        let axis = |value: i32, size: i32, looped: bool| {
            if looped {
                Some(if value < 0 {
                    size - 1
                } else if value >= size {
                    0
                } else {
                    value
                })
            } else {
                (0..size).contains(&value).then_some(value)
            }
        };
        Some((
            axis(x, self.size.0, self.loops.0)?,
            axis(y, self.size.1, self.loops.1)?,
        ))
    }

    /// the parent chain from the goal, reversed.
    fn walk_back(&self, parent: &[usize], goal_index: usize) -> Vec<(i32, i32)> {
        let height = usize::try_from(self.size.1).unwrap_or(1).max(1);
        let tile = |index: usize| {
            (
                i32::try_from(index / height).unwrap_or(0),
                i32::try_from(index % height).unwrap_or(0),
            )
        };
        let mut path = vec![tile(goal_index)];
        let mut at = goal_index;
        // Strictly decreasing costs make a cycle impossible; the bound is
        // only a guard.
        while let Some(&previous) = parent.get(at) {
            if previous == NO_PARENT || path.len() > parent.len() {
                break;
            }
            path.push(tile(previous));
            at = previous;
        }
        path.reverse();
        path
    }
}

/// An open-list record (`{x, y, key}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    x: i32,
    y: i32,
    key: i64,
}

/// MSVC's `priority_queue` with `greater`, copied step by step: the
/// order of equal keys decides which of
/// several equally long paths is found, so `BinaryHeap` is not used.
#[derive(Debug, Default)]
struct Heap {
    items: Vec<Entry>,
}

impl Heap {
    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// sift `value` up from `hole` while the parent's key is
    /// strictly greater, so it stays below equal-key parents.
    fn sift_up(&mut self, mut hole: usize, value: Entry) {
        while hole > 0 {
            let parent = (hole - 1) / 2;
            if self.items[parent].key > value.key {
                self.items[hole] = self.items[parent];
                hole = parent;
            } else {
                break;
            }
        }
        self.items[hole] = value;
    }

    fn push(&mut self, value: Entry) {
        self.items.push(value);
        let hole = self.items.len() - 1;
        self.sift_up(hole, value);
    }

    /// Takes the root, moves the hole down to a leaf through the better child
    /// (the right one when its key is not greater than the left's), and drops
    /// the old last element in by the push routine.
    fn pop(&mut self) -> Option<Entry> {
        let value = self.items.pop()?;
        if self.items.is_empty() {
            return Some(value);
        }
        let top = self.items[0];
        let bottom = self.items.len();
        let mut hole = 0;
        while hole < (bottom - 1) / 2 {
            let mut child = 2 * hole + 2;
            if self.items[child].key > self.items[child - 1].key {
                child -= 1;
            }
            self.items[hole] = self.items[child];
            hole = child;
        }
        if bottom.is_multiple_of(2) && hole == (bottom - 2) / 2 {
            self.items[hole] = self.items[bottom - 1];
            hole = bottom - 1;
        }
        self.sift_up(hole, value);
        Some(top)
    }
}

/// the answer for a found path (spec 7.8).
fn render(path: &[(i32, i32)], request: &Request, size: (i32, i32)) -> String {
    /// Numpad digit by `(dx + 1) * 3 + (dy + 1)`, y down.
    const DIGITS: [char; 9] = ['7', '4', '1', '8', '5', '2', '9', '6', '3'];
    let mut out = String::new();
    for (i, pair) in path.windows(2).enumerate() {
        // A step is cut off, with no terminator, at the `/LEN=` cap.
        if request.len != 0 && i64::from(request.len) <= i64::try_from(i).unwrap_or(i64::MAX) {
            return out;
        }
        let (from, to) = (pair[0], pair[1]);
        if request.positions {
            out.push_str(&format!("{},{}/", to.0, to.1));
        } else {
            let (dx, dy) = step_delta(from, to, request, size);
            out.push(DIGITS[usize::try_from((dx + 1) * 3 + (dy + 1)).unwrap_or(4)]);
        }
    }
    out.push_str(if request.positions { "END" } else { "/END" });
    out
}

/// A step's move on each axis, `-1`, `0` or `1`; a looping axis takes the
/// short way round.
fn step_delta(
    from: (i32, i32),
    to: (i32, i32),
    request: &Request,
    (width, height): (i32, i32),
) -> (i32, i32) {
    let delta = |from: i32, to: i32, size: i32, looped: bool| {
        let mut d = to - from;
        if looped {
            if d > size / 2 {
                d -= size;
            } else if d < -(size / 2) {
                d += size;
            }
        }
        d.clamp(-1, 1)
    };
    (
        delta(from.0, to.0, width, request.loops.0),
        delta(from.1, to.1, height, request.loops.1),
    )
}

/// What each step of `path` stores in an XY array: the tile it reaches with
/// `/POS`, else its move on each axis ([`step_delta`]).
fn step_values(path: &[(i32, i32)], request: &Request, size: (i32, i32)) -> Vec<(i32, i32)> {
    path.windows(2)
        .map(|pair| {
            if request.positions {
                pair[1]
            } else {
                step_delta(pair[0], pair[1], request, size)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
