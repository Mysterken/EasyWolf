//! The bot: planning a route over the map, walking it and answering what waits for a key.

use crate::{
    Active, BranchSnapshot, FAST_SETTLE_TICKS, FUZZ_DETOUR_PERCENT, KEY_WAIT_CYCLE, Kind, MapState,
    MapVisit, Options, PROBE_LOAD_TICKS, PROBE_SAVE_MAX_TICKS, PROBE_SLOT, Reach, Rng, Run,
    SETTLE_TICKS, STEP_TICK_LIMIT, Seen, Stop, TARGET_BLOCK_LIMIT, TARGET_TICK_LIMIT, TargetKey,
    Tile, Transition,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use wolf_core::find_path::run_find_path;
use wolf_core::interpreter::{ControlInput, EventInterpreter, OPCODE_SAVE_LOAD};
use wolf_core::save::SaveWrite;
use wolf_core::variables::EventScope;
use wolf_core::{
    Direction, InputSnapshot, MapCollision, MemorySaves, SeededRandom, TRIGGER_ACTION_KEY,
    TRIGGER_PLAYER_TOUCH,
};
use wolf_host::library::load_game_fonts;
use wolf_host::{AssetLoader, EngineHost, GameFiles, open_dir_files};
use wolf_parsers::EventCommand;
use wolf_tools::{game_data, verify_support};

pub(crate) struct Bot {
    pub(crate) options: Options,
    pub(crate) host: EngineHost,
    pub(crate) files: Arc<dyn GameFiles>,
    pub(crate) title: String,
    pub(crate) ticks: u64,
    /// Behavior anomalies the events counted over the run, by kind.
    pub(crate) anomalies: std::collections::BTreeMap<String, u64>,
    pub(crate) visits: Vec<MapVisit>,
    pub(crate) states: HashMap<u32, MapState>,
    pub(crate) transitions: Vec<Transition>,
    pub(crate) map: u32,
    pub(crate) active: Option<Active>,
    pub(crate) seen: Seen,
    pub(crate) rng: Rng,
    pub(crate) failure: Option<String>,
    /// Ticks in a row nothing ran and the hero stood still.
    pub(crate) idle_streak: u32,
    pub(crate) was_busy: bool,
    pub(crate) route_streak: u32,
    pub(crate) busy_streak: u32,
    /// The tick the last of `--max-maps` maps was entered.
    pub(crate) goal_tick: Option<u64>,
    pub(crate) messages: usize,
    pub(crate) choices_answered: usize,
    /// The last prompt answered and how many times in a row.
    pub(crate) last_prompt: (String, u32),
    /// Key waits answered in the event running now.
    pub(crate) consecutive_key_waits: u32,
    /// Checkpoints to return to, newest last (`--branch-snapshots`).
    pub(crate) snapshots: Vec<BranchSnapshot>,
    /// What was checkpointed already: (map, prompt or portal key, option).
    pub(crate) queued: HashSet<(u32, String, usize)>,
    /// The answer a restored checkpoint asks for.
    pub(crate) forced_choice: Option<(String, usize)>,
    pub(crate) backtracks: usize,
    /// The texts already checked for raw escapes and missing glyphs.
    pub(crate) checked_texts: HashSet<String>,
    /// Texts checked, and the glyph gaps found in them.
    pub(crate) texts_checked: usize,
    pub(crate) glyph_warnings: Vec<String>,
    /// See [`ExploreReport::native_save_ok`](crate::ExploreReport::native_save_ok).
    pub(crate) native_save_ok: bool,
    pub(crate) native_save_skip: Option<String>,
    /// With `--lenient`: what the tileset images are looked up in.
    pub(crate) images: Option<(
        verify_support::FileIndex,
        Option<wolf_parsers::WolfTileSetData>,
    )>,
    /// The maps entered without their tileset image, by id.
    pub(crate) skipped_maps: Vec<u32>,
}

impl Bot {
    pub(crate) fn new(options: Options) -> Result<Self, String> {
        let files = open_dir_files(&options.data_dir);
        let loaded = AssetLoader::load_from(Some(Arc::clone(&files)));
        if options.lenient {
            game_data::require_complete_lenient(&loaded, &options.data_dir)?;
        } else {
            game_data::require_complete(&loaded, &options.data_dir)?;
        }
        let images = options.lenient.then(|| {
            let tilesets = ["BasicData/TileSetData.dat", "TileSetData.dat"]
                .iter()
                .find_map(|path| files.read(path))
                .and_then(|bytes| wolf_parsers::WolfTileSetData::from_bytes(&bytes).ok());
            (verify_support::FileIndex::build(files.as_ref()), tilesets)
        });
        let title = loaded.title.clone();
        let mut host = EngineHost::new(loaded);
        load_game_fonts(&mut host, Some(&options.data_dir));
        host.use_high_res_ui();
        host.error_log_path.clone_from(&options.log_errors);
        if options.fuzz {
            host.events
                .world
                .set_random(SeededRandom::new(options.seed));
        }
        let map = host.events.map_id;
        let rng = Rng(options.seed);
        let mut bot = Self {
            options,
            host,
            files,
            title,
            ticks: 0,
            anomalies: std::collections::BTreeMap::new(),
            visits: Vec::new(),
            states: HashMap::new(),
            transitions: Vec::new(),
            map,
            active: None,
            seen: Seen::default(),
            rng,
            failure: None,
            idle_streak: 0,
            was_busy: false,
            route_streak: 0,
            busy_streak: 0,
            goal_tick: None,
            messages: 0,
            choices_answered: 0,
            last_prompt: (String::new(), 0),
            consecutive_key_waits: 0,
            snapshots: Vec::new(),
            queued: HashSet::new(),
            forced_choice: None,
            backtracks: 0,
            checked_texts: HashSet::new(),
            texts_checked: 0,
            glyph_warnings: Vec::new(),
            native_save_ok: false,
            native_save_skip: Some("not tried".to_owned()),
            images,
            skipped_maps: Vec::new(),
        };
        bot.visit(map);
        Ok(bot)
    }

    // -----------------------------------------------------------------------
    // The exploration loop
    // -----------------------------------------------------------------------

    pub(crate) fn explore(&mut self) -> Stop {
        match self.run() {
            Err(stop) => stop,
            Ok(()) => unreachable!("the exploration loop only ends in a stop"),
        }
    }

    pub(crate) fn run(&mut self) -> Run {
        loop {
            if self.host.events.interpreter.choices().is_some() {
                self.answer_choice()?;
            } else if self.host.events.shown_message().is_some() {
                self.read_message()?;
            } else if self.host.events.interpreter.is_waiting_for_key() {
                self.consecutive_key_waits += 1;
                self.answer_key_wait()?;
            } else if self.host.events.is_busy()
                || self.host.player.is_moving
                || self.idle_streak < self.settle_ticks()
            {
                self.tick()?;
            } else {
                self.arrived()?;
                match self.act() {
                    Err(Stop::Exhausted) if self.backtrack() => {}
                    other => other?,
                }
            }
        }
    }

    /// Saves the game as it stands to slot 1 of an in-memory folder (the game's own `Save/` is
    /// never touched), loads it back and steps a few ticks. Records whether the save was a
    /// Game.exe one and, if not, why. Skipped after a failed run, whose state is not worth saving.
    pub(crate) fn probe_native_save(&mut self) {
        if self.failure.is_some() {
            self.native_save_skip = Some("run failed before the probe".to_owned());
            return;
        }
        let saves = Rc::new(MemorySaves::new());
        self.host.set_save_files(saves);
        let slot_command = |mode: i32| EventCommand {
            command_type: OPCODE_SAVE_LOAD,
            int_args: vec![mode, PROBE_SLOT],
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        };
        let scope = EventScope {
            map_id: self.host.events.map_id,
            event_id: 0,
        };
        // A dedicated interpreter: the host's own may be parked on an active game event.
        let mut probe = EventInterpreter::new();
        probe.start(scope, &[slot_command(0)]);
        probe.resume(&ControlInput::NONE, &mut self.host.events.world);
        // A transition, scroll or route hold makes `resume` return at once: tick until it clears.
        for _ in 0..PROBE_SAVE_MAX_TICKS {
            if self.host.events.world.saves.last_write().is_some() {
                break;
            }
            self.host.step();
            probe.resume(&ControlInput::NONE, &mut self.host.events.world);
        }
        match self.host.events.world.saves.last_write() {
            Some((SaveWrite::Native | SaveWrite::NativeRebuilt, _)) => {
                self.native_save_ok = true;
                self.native_save_skip = None;
            }
            Some((SaveWrite::Snapshot(skip), _)) => {
                self.native_save_ok = false;
                self.native_save_skip = Some(format!("{skip:?}"));
            }
            Some((SaveWrite::Failed, _)) => {
                self.native_save_ok = false;
                self.native_save_skip = Some("write failed".to_owned());
            }
            None => {
                self.native_save_ok = false;
                self.native_save_skip = Some("no save command ran".to_owned());
            }
        }
        // Load slot 1 back and step on: a load fault panics or records a fault.
        let scope = EventScope {
            map_id: self.host.events.map_id,
            event_id: 0,
        };
        let mut probe = EventInterpreter::new();
        probe.start(scope, &[slot_command(1)]);
        probe.resume(&ControlInput::NONE, &mut self.host.events.world);
        for _ in 0..PROBE_LOAD_TICKS {
            self.host.step();
        }
    }

    /// Quiet ticks on a map before the bot plans.
    pub(crate) fn settle_ticks(&self) -> u32 {
        if self.options.fast_sim {
            FAST_SETTLE_TICKS
        } else {
            SETTLE_TICKS
        }
    }

    /// Answers the key wait of a custom menu (command 123), the
    /// [`Self::consecutive_key_waits`]th of the event. Waits 1 and 2 confirm
    /// the default (a picture title screen's first item); 3, 4 and 5 move
    /// down, right and down twice and confirm (the second item of a vertical
    /// menu, of a horizontal one, the third); 6 backs out with cancel, and the
    /// cycle starts over.
    pub(crate) fn answer_key_wait(&mut self) -> Run {
        let wait = self.consecutive_key_waits.clamp(1, KEY_WAIT_CYCLE);
        if wait >= KEY_WAIT_CYCLE {
            self.consecutive_key_waits = 0;
        }
        if self.options.fuzz && self.rng.chance(30) {
            return self.tap(cancel());
        }
        let (moves, cancels) = key_wait_presses(wait);
        if cancels {
            return self.tap(cancel());
        }
        for &direction in moves {
            self.tap(held(direction))?;
        }
        self.tap(action())
    }

    /// Returns to the newest checkpoint that can be restored, to try its
    /// other branch; false when there is none, or the budget is spent.
    pub(crate) fn backtrack(&mut self) -> bool {
        if self.ticks >= self.options.max_ticks || self.visits.len() >= self.options.max_maps {
            return false;
        }
        while let Some(snapshot) = self.snapshots.pop() {
            let at = (snapshot.player.tile_x, snapshot.player.tile_y);
            // The map is loaded again when the bot left it; the checkpoint's
            // runner and hero then replace what the transfer set up.
            if self.host.events.map_id != snapshot.map_id
                && self.host.transfer(snapshot.map_id, at.0, at.1).is_err()
            {
                continue;
            }
            println!(
                "[tick {}] Map {} -> backtracking to Map {} ({} checkpoint(s) left{})",
                self.ticks,
                self.map,
                snapshot.map_id,
                self.snapshots.len(),
                snapshot
                    .forced_choice
                    .as_ref()
                    .map_or(String::new(), |(_, option)| format!(", option {option}")),
            );
            self.host.events = snapshot.events;
            self.host.player = snapshot.player;
            self.host.input = InputSnapshot::default();
            self.states = snapshot.states;
            self.forced_choice = snapshot.forced_choice;
            self.map = snapshot.map_id;
            self.visit(self.map);
            self.active = None;
            self.idle_streak = 0;
            self.was_busy = self.host.events.is_busy();
            self.route_streak = 0;
            self.busy_streak = 0;
            self.consecutive_key_waits = 0;
            self.last_prompt = (String::new(), 0);
            self.backtracks += 1;
            return true;
        }
        false
    }

    /// Keeps a checkpoint of the run as it is, unless the budget of
    /// checkpoints is spent or this branch was kept already. `branch` names
    /// what sets it apart (a prompt, a portal); `forced_choice` is the answer
    /// to give when it is restored.
    pub(crate) fn checkpoint(
        &mut self,
        branch: &str,
        option: usize,
        forced: Option<(String, usize)>,
    ) {
        if self.snapshots.len() >= self.options.branch_snapshots
            || !self.queued.insert((self.map, branch.to_owned(), option))
        {
            return;
        }
        self.snapshots.push(BranchSnapshot {
            map_id: self.map,
            player: self.host.player.clone(),
            events: self.host.events.clone(),
            states: self.states.clone(),
            forced_choice: forced,
        });
    }

    /// The hero has stood still on a quiet map for a while: capture the map
    /// once, and stop if the goal was met on arrival.
    pub(crate) fn arrived(&mut self) -> Run {
        self.arrived_now();
        if self.goal_tick.is_some() {
            return Err(Stop::Complete);
        }
        Ok(())
    }

    /// One step of the plan: choose a target, walk toward it, or interact.
    pub(crate) fn act(&mut self) -> Run {
        self.fuzz_detour()?;
        let (reach, obstacles) = self.reach();
        if self
            .active
            .as_ref()
            .is_some_and(|a| self.ticks.saturating_sub(a.started) > TARGET_TICK_LIMIT)
        {
            self.give_up("took too long");
        }
        if self.active.is_none() {
            self.active = self.plan(&reach);
        }
        let Some(active) = self.active.as_ref() else {
            return Err(Stop::Exhausted);
        };
        let (stand, toward, key) = (active.stand, active.toward, active.key);
        let here = (self.host.player.tile_x, self.host.player.tile_y);
        if here != stand {
            return self.walk_toward(stand, &reach, &obstacles);
        }
        // Standing on the tile: do what the target is for.
        self.active = None;
        self.state().tried.insert(key);
        match key.2 {
            Kind::Action => {
                self.face(toward)?;
                self.tap(action())
            }
            Kind::Portal => {
                // A portal may lead to a one-way room: keep the rest of this
                // map for later.
                if self.options.branch_snapshots > 0 && self.untried_remain(&reach) {
                    self.checkpoint(&format!("portal {}:{}", key.0, key.1), 0, None);
                }
                self.step(toward).map(drop)
            }
        }
    }

    /// Whether an event of this map is left to try from where the hero is.
    pub(crate) fn untried_remain(&mut self, reach: &Reach) -> bool {
        let start = (self.host.player.tile_x, self.host.player.tile_y);
        let distance = Self::distances(reach, start);
        let tried = self.states.entry(self.map).or_default().tried.clone();
        self.host
            .map
            .events
            .iter()
            .enumerate()
            .any(|(index, event)| {
                self.candidate(index, event, &tried, &distance, start)
                    .is_some()
            })
    }

    /// A fuzz run's detour from the plan: now and then the bot wanders, flips
    /// between directions, holds two at once, runs into the map's edge or
    /// mashes action and cancel together, then plans again from wherever the
    /// hero stands (and from whatever the presses started).
    pub(crate) fn fuzz_detour(&mut self) -> Run {
        if !self.options.fuzz || !self.rng.chance(FUZZ_DETOUR_PERCENT) {
            return Ok(());
        }
        match self.rng.below(5) {
            0 => {
                for _ in 0..=self.rng.below(4) {
                    let direction = self.rng.direction();
                    self.step(direction)?;
                }
            }
            1 => {
                let (first, second) = (self.rng.direction(), self.rng.direction());
                for _ in 0..2 + self.rng.below(6) {
                    self.press(held(first), 1)?;
                    self.press(held(second), 1)?;
                }
            }
            2 => {
                let (first, second) = (self.rng.direction(), self.rng.direction());
                let ticks = 1 + self.rng.below(4);
                self.press(both(held(first), held(second)), ticks)?;
            }
            3 => {
                let direction = self.rng.direction();
                let ticks = 8 + self.rng.below(16);
                self.press(held(direction), ticks)?;
            }
            _ => {
                for _ in 0..2 + self.rng.below(6) {
                    let (first, second) = if self.rng.chance(50) {
                        (action(), cancel())
                    } else {
                        (cancel(), action())
                    };
                    self.press(first, 1)?;
                    self.press(second, 1)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn give_up(&mut self, why: &str) {
        if let Some(active) = self.active.take() {
            let key = active.key;
            println!(
                "[tick {}] Map {}: gave up on event {} ({why})",
                self.ticks, self.map, key.0
            );
            self.state().tried.insert(key);
        }
    }

    // -----------------------------------------------------------------------
    // Reachability and planning
    // -----------------------------------------------------------------------

    /// The tiles the hero can walk to, each with the tile before it on a
    /// shortest path (the hero's own maps to itself), and the tiles that
    /// block the way. Solid events block, as do tiles the hero was stopped
    /// at; the map's tiles decide the rest ([`MapCollision::is_fully_passable`]).
    pub(crate) fn reach(&mut self) -> (Reach, HashSet<Tile>) {
        let mut obstacles: HashSet<(i32, i32)> = self
            .host
            .events
            .solid_event_tiles(&self.host.map.events)
            .into_iter()
            .collect();
        obstacles.extend(self.state().blocked.iter().copied());
        let collision = MapCollision::new(&self.host.map, self.host.tileset());
        let start = (self.host.player.tile_x, self.host.player.tile_y);
        let mut parent = HashMap::from([(start, start)]);
        let mut queue = VecDeque::from([start]);
        while let Some(tile) = queue.pop_front() {
            for direction in Direction::CARDINAL {
                let (dx, dy) = direction.to_delta();
                let next = (tile.0.saturating_add(dx), tile.1.saturating_add(dy));
                if !parent.contains_key(&next)
                    && !obstacles.contains(&next)
                    && collision.is_fully_passable(next.0, next.1)
                {
                    parent.insert(next, tile);
                    queue.push_back(next);
                }
            }
        }
        if let Some(visit) = self.visits.iter_mut().find(|v| v.id == self.map) {
            visit.reachable = visit.reachable.max(parent.len());
        }
        (parent, obstacles)
    }

    /// The number of steps from the hero to each tile of `reach`.
    pub(crate) fn distances(reach: &Reach, start: (i32, i32)) -> HashMap<(i32, i32), u32> {
        let mut distance = HashMap::new();
        for &tile in reach.keys() {
            let mut steps = 0_u32;
            let mut at = tile;
            while at != start {
                at = reach[&at];
                steps += 1;
            }
            distance.insert(tile, steps);
        }
        distance
    }

    /// The nearest untried event: confirm-key events first, then exits.
    pub(crate) fn plan(&mut self, reach: &Reach) -> Option<Active> {
        let start = (self.host.player.tile_x, self.host.player.tile_y);
        let distance = Self::distances(reach, start);
        let tried = self.states.entry(self.map).or_default().tried.clone();
        let mut best: [Option<(u32, Active)>; 2] = [None, None];
        for (index, event) in self.host.map.events.iter().enumerate() {
            let Some((steps, active)) = self.candidate(index, event, &tried, &distance, start)
            else {
                continue;
            };
            let slot = &mut best[usize::from(active.key.2 == Kind::Portal)];
            if slot
                .as_ref()
                .is_none_or(|(best_steps, _)| steps < *best_steps)
            {
                *slot = Some((steps, active));
            }
        }
        let [action, portal] = best;
        let (_, active) = if self.options.exits_first {
            portal.or(action)
        } else {
            action.or(portal)
        }?;
        println!(
            "[tick {}] Map {}: heading for {} event {} at {:?} (stand on {:?})",
            self.ticks,
            self.map,
            match active.key.2 {
                Kind::Action => "confirm-key",
                Kind::Portal => "touch",
            },
            active.key.0,
            self.event_tile(active.key.0),
            active.stand,
        );
        Some(active)
    }

    /// The target `event` (the map's `index`th) makes for the hero standing
    /// on `start`, with the steps to its stand tile: its page now showing
    /// starts on the confirm key or on touch, has commands, was not tried and
    /// has a tile to stand on within `distance`.
    pub(crate) fn candidate(
        &self,
        index: usize,
        event: &wolf_parsers::map::WolfMapEvent,
        tried: &HashSet<TargetKey>,
        distance: &HashMap<Tile, u32>,
        start: Tile,
    ) -> Option<(u32, Active)> {
        let events = &self.host.events;
        let page_index = events.shown_page_index(event)?;
        let page = event.pages.get(page_index)?;
        let kind = match page.trigger_type {
            TRIGGER_ACTION_KEY => Kind::Action,
            TRIGGER_PLAYER_TOUCH => Kind::Portal,
            _ => return None,
        };
        let key = (event.id, page_index, kind);
        if page.commands.is_empty() || tried.contains(&key) {
            return None;
        }
        let at = events.event_position(index, event);
        // Where the hero may stand, nearest first: beside the event (facing
        // it), or on a walk-through event's own tile.
        let mut stands: Vec<(Tile, Direction)> = Direction::CARDINAL
            .iter()
            .map(|&toward| {
                let (dx, dy) = toward.to_delta();
                ((at.0 - dx, at.1 - dy), toward)
            })
            .collect();
        if kind == Kind::Portal {
            stands.push((at, Direction::Down));
        }
        let (steps, stand, toward) = stands
            .into_iter()
            .filter_map(|(stand, toward)| Some((*distance.get(&stand)?, stand, toward)))
            .min_by_key(|&(steps, ..)| steps)?;
        // Standing on the exit already: only leaving and re-entering would
        // trigger it.
        if kind == Kind::Portal && stand == start && stand == at {
            return None;
        }
        Some((
            steps,
            Active {
                key,
                stand,
                toward,
                started: self.ticks,
                blocks: 0,
            },
        ))
    }

    pub(crate) fn event_tile(&self, id: u32) -> Option<(i32, i32)> {
        let index = self.host.map.events.iter().position(|e| e.id == id)?;
        Some(
            self.host
                .events
                .event_position(index, &self.host.map.events[index]),
        )
    }

    // -----------------------------------------------------------------------
    // Moving
    // -----------------------------------------------------------------------

    /// The first step of the engine's own path search (`<<FIND_PATH_DIR4>>`,
    /// refusing a blocked destination) from `here` to `stand`, over the map's
    /// tiles alone: events do not block it. `None` when there is no way, no
    /// tileset, or nothing to walk.
    pub(crate) fn engine_step(&self, here: (i32, i32), stand: (i32, i32)) -> Option<Direction> {
        let tiles = self.host.events.world.map_info.grid.unit_tiles()?;
        let command = format!(
            "<<FIND_PATH_DIR4/v2/SX={}/SY={}/EX={}/EY={}>>",
            here.0, here.1, stand.0, stand.1
        );
        let answer = run_find_path(&command, Some(&tiles), &[], None, (false, false));
        let digit = u8::try_from(answer.chars().next()?.to_digit(10)?).ok()?;
        Direction::from_numpad(digit)
    }

    /// One tile toward `stand`: the engine's own path search, unless that
    /// walks into an obstacle (it ignores events), then the bot's path.
    pub(crate) fn walk_toward(
        &mut self,
        stand: (i32, i32),
        reach: &Reach,
        obstacles: &HashSet<(i32, i32)>,
    ) -> Run {
        let here = (self.host.player.tile_x, self.host.player.tile_y);
        let engine_step = self.engine_step(here, stand).filter(|direction| {
            let (dx, dy) = direction.to_delta();
            !obstacles.contains(&(here.0 + dx, here.1 + dy))
        });
        let direction = engine_step.or_else(|| {
            // The tile on the way from `here` is the one whose parent is `here`.
            reach.contains_key(&stand).then_some(())?;
            let mut at = stand;
            while reach[&at] != here {
                at = reach[&at];
            }
            Direction::from_delta(at.0 - here.0, at.1 - here.1)
        });
        let Some(direction) = direction else {
            self.give_up("no way there");
            return Ok(());
        };
        if self.step(direction)? {
            return Ok(());
        }
        let (dx, dy) = direction.to_delta();
        let blocked = (here.0 + dx, here.1 + dy);
        self.state().blocked.insert(blocked);
        if let Some(active) = self.active.as_mut() {
            active.blocks += 1;
            if active.blocks >= TARGET_BLOCK_LIMIT {
                self.give_up("blocked");
            }
        }
        Ok(())
    }

    /// Holds `direction` until the hero begins a step or an event starts (a
    /// held key chains steps, so it is released as the step begins), then
    /// lets the step end. `false` when the hero never moved.
    pub(crate) fn step(&mut self, direction: Direction) -> Run<bool> {
        let begun = self.hold_until(direction, |host| {
            host.player.is_moving || host.events.is_busy()
        })?;
        if begun {
            while self.host.player.is_moving {
                self.tick()?;
            }
        }
        Ok(begun)
    }

    /// Turns the hero toward `direction`; a solid event only turns it.
    pub(crate) fn face(&mut self, direction: Direction) -> Run {
        if self.host.player.facing == direction {
            return Ok(());
        }
        self.hold_until(direction, |host| host.player.facing == direction)?;
        self.tick()
    }

    /// Holds `direction` up to [`STEP_TICK_LIMIT`] ticks until `done` holds.
    pub(crate) fn hold_until(
        &mut self,
        direction: Direction,
        done: impl Fn(&EngineHost) -> bool,
    ) -> Run<bool> {
        self.host.input = held(direction);
        let mut reached = false;
        for _ in 0..STEP_TICK_LIMIT {
            if let Err(stop) = self.tick() {
                self.host.input = InputSnapshot::default();
                return Err(stop);
            }
            if done(&self.host) {
                reached = true;
                break;
            }
        }
        self.host.input = InputSnapshot::default();
        Ok(reached)
    }

    /// Holds `input` for `ticks` ticks, then lets go.
    pub(crate) fn press(&mut self, input: InputSnapshot, ticks: u32) -> Run {
        self.host.input = input;
        let mut result = Ok(());
        for _ in 0..ticks {
            result = self.tick();
            if result.is_err() {
                break;
            }
        }
        self.host.input = InputSnapshot::default();
        result
    }

    /// A key press: one tick down, one tick up.
    pub(crate) fn tap(&mut self, input: InputSnapshot) -> Run {
        self.host.input = input;
        let down = self.tick();
        self.host.input = InputSnapshot::default();
        down?;
        self.tick()
    }

    // -----------------------------------------------------------------------
    // Dialogue and choices
    // -----------------------------------------------------------------------
}

/// The presses that answer the `wait`th key wait (from 1) of an event: the
/// directions to tap before the confirm, or a cancel instead. The cycle is
/// [`KEY_WAIT_CYCLE`] long.
pub(crate) fn key_wait_presses(wait: u32) -> (&'static [Direction], bool) {
    match wait {
        3 => (&[Direction::Down], false),
        4 => (&[Direction::Right], false),
        5 => (&[Direction::Down, Direction::Down], false),
        KEY_WAIT_CYCLE => (&[], true),
        _ => (&[], false),
    }
}

pub(crate) fn action() -> InputSnapshot {
    InputSnapshot {
        action: true,
        ..InputSnapshot::default()
    }
}

pub(crate) fn cancel() -> InputSnapshot {
    InputSnapshot {
        cancel: true,
        ..InputSnapshot::default()
    }
}

/// `a` and `b` pressed together.
pub(crate) fn both(a: InputSnapshot, b: InputSnapshot) -> InputSnapshot {
    InputSnapshot {
        up: a.up || b.up,
        down: a.down || b.down,
        left: a.left || b.left,
        right: a.right || b.right,
        ..InputSnapshot::default()
    }
}

pub(crate) fn held(direction: Direction) -> InputSnapshot {
    let mut input = InputSnapshot::default();
    match direction {
        Direction::Up => input.up = true,
        Direction::Down => input.down = true,
        Direction::Left => input.left = true,
        _ => input.right = true,
    }
    input
}
