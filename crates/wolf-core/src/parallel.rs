//! Common events started by their trigger instead of a call: parallel ones
//! run beside the main event every tick; autorun ones run as the main event
//! ([`crate::EventRunner`] starts those). Map events whose page has the
//! "Parallel Process" trigger run the same way, see [`ParallelMapEvents`].
//!
//! Each parallel common event has its own interpreter, kept for the whole
//! game. Which events hold a live slot is decided apart from running them:
//! [`ParallelCommonEvents::refresh`] activates an event while its trigger
//! allows ([`CommonEventDef::may_start`]) and destroys its run once it does
//! not. [`ParallelCommonEvents::tick`] runs the active events, whatever their
//! condition says by then; on reaching the end (or `172` in its root frame)
//! a run starts again on the next tick. Waits, key waits, loops and calls work as in the main event; the
//! common self variables are the event's own, so they carry over from one
//! pass to the next (Sample Game CE 48 "Base System Auto-Init" sets `C[99]`
//! once done, and on later passes finds it set and waits for good).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::audio::SoundEffect;
use crate::command_list::CommandList;
use crate::common_event::{CommonEventDef, Trigger};
use crate::interpreter::{
    AnomalyCounters, ControlInput, EventInterpreter, EventWorld, InterpreterSignal,
    MAX_COMMANDS_PER_RESUME, RouteResume, UnsupportedCommand,
};
use crate::message::ShownMessage;
use crate::variables::EventScope;
use wolf_parsers::EventCommand;

/// `EventScope::event_id` of a common event started by its trigger: there is
/// no map event, so `1100000 + n` names variables no map event uses.
pub const NO_MAP_EVENT: u32 = u32::MAX;

/// The scope a triggered common event runs in on map `map_id`.
pub fn trigger_scope(map_id: u32) -> EventScope {
    EventScope {
        map_id,
        event_id: NO_MAP_EVENT,
    }
}

/// What starts the routes a command 201 queued while a run resumes: gets the world the run
/// reads and writes, with the routes in [`EventWorld::move_routes`].
pub type RouteStarter<'a> = &'a mut dyn FnMut(&mut EventWorld);

/// [`EventInterpreter::resume`] for `run`; with a `starter`, each command 201 starts its route
/// at once ([`EventInterpreter::resume_to_route`]). Past [`MAX_COMMANDS_PER_RESUME`] starts in
/// one call the run goes on without, as a loop of 201s must still end the tick.
fn resume_run(
    run: &mut EventInterpreter,
    input: &ControlInput,
    world: &mut EventWorld,
    starter: Option<RouteStarter<'_>>,
) -> Option<InterpreterSignal> {
    if let Some(start) = starter {
        for _ in 0..MAX_COMMANDS_PER_RESUME {
            match run.resume_to_route(input, world) {
                RouteResume::Done(signal) => return signal,
                RouteResume::RouteStarted => start(world),
            }
        }
    }
    run.resume(input, world)
}

/// [`resume_run`], then marks the window taken if the run is left with one open.
fn resume_run_with_window(
    run: &mut EventInterpreter,
    input: &ControlInput,
    world: &mut EventWorld,
    starter: Option<RouteStarter<'_>>,
) -> Option<InterpreterSignal> {
    let signal = resume_run(run, input, world, starter);
    world.window_taken |= run.has_prompt();
    signal
}

/// The parallel common events ([`Trigger::Parallel`],
/// [`Trigger::ParallelAlways`]) and their runs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParallelCommonEvents {
    /// One interpreter per parallel common event met so far, by ID. Kept
    /// while the event is idle, so each skipped command is reported once.
    runs: BTreeMap<u32, EventInterpreter>,
    /// The events holding a live slot, as of the last [`Self::refresh`].
    active: BTreeSet<u32>,
    /// The triggered events of the tick in progress, kept between ticks (empty then) so that
    /// listing them takes no allocation.
    listed: Vec<Arc<CommonEventDef>>,
    /// The window of a run that was stopped while it was open: it stays up until the player
    /// answers or closes it, and nothing resumes behind it. Saved in its own section.
    pub(crate) left: Option<EventInterpreter>,
}

impl ParallelCommonEvents {
    /// Creates a runner with no common event running.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stops every run where it stands and leaves them idle, call stacks
    /// emptied (a game was loaded): the events start over on their triggers
    /// at the next tick.
    pub fn purge(&mut self) {
        for run in self.runs.values_mut() {
            run.purge();
        }
        self.active.clear();
        self.listed.clear();
        self.left = None;
    }

    /// Creates and destroys the live slots: a [`Trigger::ParallelAlways`]
    /// event gets one, a [`Trigger::Parallel`] one gets one while its
    /// condition holds, and loses it, its run stopped where it stands, once
    /// the condition fails. The window it had open stays.
    pub fn refresh(&mut self, world: &EventWorld, map_id: u32) {
        let scope = trigger_scope(map_id);
        for event in world.common_events.triggered() {
            let holds = match event.trigger {
                Trigger::ParallelAlways => true,
                Trigger::Parallel => event.may_start(&world.variables, &world.common_selves, scope),
                Trigger::Autorun | Trigger::CallOnly => continue,
            };
            if holds {
                self.active.insert(event.id);
            } else if self.active.remove(&event.id)
                && let Some(run) = self.runs.get_mut(&event.id)
            {
                match run.take_window() {
                    Some(window) => self.left = Some(window),
                    None => run.purge(),
                }
            }
        }
    }

    /// Every run that can hold a window: the stopped one's, then the live ones.
    fn windows(&self) -> impl Iterator<Item = &EventInterpreter> {
        self.left.iter().chain(self.runs.values())
    }

    fn windows_mut(&mut self) -> impl Iterator<Item = &mut EventInterpreter> {
        self.left.iter_mut().chain(self.runs.values_mut())
    }

    /// Advances every active parallel common event ([`Self::refresh`]) by one
    /// tick, in ID order: an idle one starts from its first command, then it
    /// resumes with `input` until it waits, shows a message or
    /// ends.
    ///
    /// Returns the first [`InterpreterSignal::MapTransfer`] requested; the
    /// event goes on after it on the next tick. A [`InterpreterSignal::GameLoaded`] (command
    /// 220 loaded a game) is returned at once and stops the events after it; the caller clears
    /// the rest of the execution state. Its messages and choice
    /// prompts are the game's windows, as the main event's are ([`Self::shown_message`],
    /// [`Self::choosing`]).
    pub fn tick(
        &mut self,
        input: &ControlInput,
        world: &mut EventWorld,
        map_id: u32,
    ) -> Option<InterpreterSignal> {
        let signal = self.tick_routes(input, world, map_id, None);
        world.window_taken = false;
        signal
    }

    /// [`Self::tick`], with `starter` starting the routes of command 201 as the command runs.
    pub fn tick_routes(
        &mut self,
        input: &ControlInput,
        world: &mut EventWorld,
        map_id: u32,
        mut starter: Option<RouteStarter<'_>>,
    ) -> Option<InterpreterSignal> {
        let scope = trigger_scope(map_id);
        let mut events = std::mem::take(&mut self.listed);
        events.extend(
            world
                .common_events
                .triggered()
                .filter(|event| self.active.contains(&event.id))
                .cloned(),
        );
        let mut transfer = None;
        for event in &events {
            let run = self
                .runs
                .entry(event.id)
                .or_insert_with(EventInterpreter::parallel_common);
            if !run.is_running() {
                run.start_common(scope, event);
            }
            // A run with an open window resumes without presses (the window takes the
            // answer after the hero's input); a sibling still sees the press edge.
            let spent;
            let run_input = if run.has_prompt() {
                spent = input.without_presses();
                &spent
            } else {
                input
            };
            match resume_run_with_window(
                run,
                run_input,
                world,
                match &mut starter {
                    Some(start) => Some(&mut **start),
                    None => None,
                },
            ) {
                Some(
                    signal @ (InterpreterSignal::MapTransfer { .. }
                    | InterpreterSignal::ReturnToTitle
                    | InterpreterSignal::RestartGame { .. }),
                ) => {
                    transfer.get_or_insert(signal);
                }
                // A load stops the frame's other interpreters: the events after this one do
                // not run, and none resumes mid-command in the game that was loaded.
                Some(signal @ InterpreterSignal::GameLoaded { .. }) => {
                    transfer = Some(signal);
                    self.runs.values_mut().for_each(EventInterpreter::purge);
                    self.left = None;
                    break;
                }
                _ => {}
            }
        }
        events.clear();
        self.listed = events;
        transfer
    }

    /// [`EventInterpreter::advance_choice_window`] for every run.
    pub(crate) fn advance_choice_windows(&mut self) {
        for run in self.windows_mut() {
            if !run.choice_window_held() {
                run.advance_choice_window();
            }
        }
    }

    /// True while a parallel common event's message or choice prompt waits for an answer.
    pub fn has_prompt(&self) -> bool {
        self.windows().any(EventInterpreter::has_prompt)
    }

    /// Answers the open prompts of the parallel common events with `input`
    /// ([`EventInterpreter::answer_prompt`]). True if one was answered.
    pub fn answer_prompt(&mut self, input: &ControlInput, world: &mut EventWorld) -> bool {
        let mut answered = false;
        for run in self.windows_mut().filter(|run| run.has_prompt()) {
            answered |= run.answer_prompt(input, world);
        }
        answered
    }

    /// The message a parallel common event shows, the lowest event ID first.
    pub fn shown_message(&self) -> Option<&ShownMessage> {
        self.windows().find_map(EventInterpreter::shown_message)
    }

    /// True while parallel common event `id` is in a run.
    pub fn is_running(&self, id: u32) -> bool {
        self.runs.get(&id).is_some_and(EventInterpreter::is_running)
    }

    /// The IDs of the parallel common events in a run, ascending.
    pub fn running_ids(&self) -> Vec<u32> {
        self.runs
            .iter()
            .filter(|(_, run)| run.is_running())
            .map(|(&id, _)| id)
            .collect()
    }

    /// The interpreter of parallel common event `id`, once it has started.
    pub fn run(&self, id: u32) -> Option<&EventInterpreter> {
        self.runs.get(&id)
    }

    /// The run that has a choice prompt open, the lowest ID first.
    pub fn choosing(&self) -> Option<&EventInterpreter> {
        self.windows().find(|run| run.choices().is_some())
    }

    /// [`Self::choosing`] for a caller that sets the prompt's cursor.
    pub fn choosing_mut(&mut self) -> Option<&mut EventInterpreter> {
        self.windows_mut().find(|run| run.choices().is_some())
    }

    /// The sound effects requested since the last call, by event ID, then
    /// oldest first.
    pub fn take_sounds(&mut self) -> Vec<SoundEffect> {
        self.windows_mut()
            .flat_map(EventInterpreter::take_sounds)
            .collect()
    }

    /// The commands skipped since the last call, by event ID, then oldest
    /// first.
    pub fn take_unsupported(&mut self) -> Vec<UnsupportedCommand> {
        self.runs
            .values_mut()
            .flat_map(EventInterpreter::take_unsupported)
            .collect()
    }

    /// The behavior anomalies counted since the last call, summed over the runs.
    pub fn take_anomalies(&mut self) -> AnomalyCounters {
        let mut all = AnomalyCounters::default();
        for run in self.runs.values_mut() {
            all.merge(&run.take_anomalies());
        }
        all
    }
}

/// A map event page with the "Parallel Process" trigger (`trigger_type`
/// 2) shown this tick: the event, the page's index and its commands.
#[derive(Debug, Clone, Copy)]
pub struct ParallelPage<'a> {
    /// The event's ID.
    pub event_id: u32,
    /// The page's index.
    pub page: usize,
    /// The page's commands.
    pub commands: &'a [EventCommand],
}

/// The map events whose active page runs in parallel, as in Game.exe.
///
/// When an event switches to a page, the interpreters kept for
/// it (a container keyed by event ID) are cleared; a page
/// with trigger 2 gets a new one. Each frame the map update
/// visits the events in map order: an idle
/// interpreter (no command list) starts the page's
/// commands again, then runs until it waits, shows a message or ends.
/// This happens before the main event runs, and only while
/// the event is not being erased (erasing is not
/// modelled).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParallelMapEvents {
    /// The run of each event with a parallel page, by event ID: the page it
    /// started with and its interpreter.
    runs: BTreeMap<u32, (usize, EventInterpreter)>,
    /// The command list each run starts again with, one copy per event: a page that ends starts
    /// again on the next tick, and shares this list instead of copying the page's.
    commands: BTreeMap<u32, Arc<CommandList>>,
    /// As [`ParallelCommonEvents`]' `left`.
    pub(crate) left: Option<EventInterpreter>,
}

impl ParallelMapEvents {
    /// Creates a runner with no map event page running.
    pub fn new() -> Self {
        Self::default()
    }

    /// Shares the command lists of the runs a savestate restored again: a running run started
    /// with its page's list, which its first frame holds.
    pub(crate) fn rebind_shared_commands(&mut self) {
        self.commands = self
            .runs
            .iter()
            .filter_map(|(&id, (_, run))| Some((id, Arc::clone(run.root_commands()?))))
            .collect();
    }

    /// Stops every run (a new map was loaded). An open window stays.
    pub fn clear(&mut self) {
        self.keep_where(|_, _| false);
        self.commands.clear();
    }

    /// Stops every run and closes its window (a game was loaded).
    pub fn purge(&mut self) {
        self.runs.clear();
        self.commands.clear();
        self.left = None;
    }

    fn windows(&self) -> impl Iterator<Item = &EventInterpreter> {
        self.left
            .iter()
            .chain(self.runs.values().map(|(_, run)| run))
    }

    fn windows_mut(&mut self) -> impl Iterator<Item = &mut EventInterpreter> {
        self.left
            .iter_mut()
            .chain(self.runs.values_mut().map(|(_, run)| run))
    }

    /// Advances the parallel pages shown this tick, in `pages` order (map
    /// order), in `map_id`'s scope. An event whose page changed since its
    /// last tick starts over, and an event with no parallel page stops.
    ///
    /// Returns the first [`InterpreterSignal::MapTransfer`] requested; the
    /// event goes on after it on the next tick. A [`InterpreterSignal::GameLoaded`] (command
    /// 220 loaded a game) is returned at once and stops the events after it; the caller clears
    /// the rest of the execution state. Messages wait for confirm like
    /// the main event's, but are not shown; choice prompts are
    /// ([`Self::choosing`], [`crate::EventRunner::shown_choices`]).
    pub fn tick(
        &mut self,
        pages: &[ParallelPage<'_>],
        input: &ControlInput,
        world: &mut EventWorld,
        map_id: u32,
    ) -> Option<InterpreterSignal> {
        self.keep(pages);
        let mut transfer = None;
        for page in pages {
            if let Some(signal) = self.run_page(page, input, world, map_id) {
                transfer.get_or_insert(signal);
            }
        }
        transfer
    }

    /// Stops the runs of events whose parallel page is not in `pages` (it
    /// changed, or the event shows another page).
    pub fn keep(&mut self, pages: &[ParallelPage<'_>]) {
        self.keep_where(|id, page| pages.iter().any(|p| p.event_id == id && p.page == page));
    }

    /// [`Self::keep`] for a caller that knows which `(event ID, page)` pairs are shown without
    /// listing them as pages.
    pub fn keep_where(&mut self, shown: impl Fn(u32, usize) -> bool) {
        let left = &mut self.left;
        self.runs.retain(|id, (page, run)| {
            let keep = shown(*id, *page);
            if !keep && let Some(window) = run.take_window() {
                *left = Some(window);
            }
            keep
        });
    }

    /// One frame of `page`'s run, started again when idle; its
    /// [`InterpreterSignal::MapTransfer`], if it asks for one. Call
    /// [`Self::keep`] first in the frame.
    pub fn run_page(
        &mut self,
        page: &ParallelPage<'_>,
        input: &ControlInput,
        world: &mut EventWorld,
        map_id: u32,
    ) -> Option<InterpreterSignal> {
        let signal = self.run_page_routes(page, input, world, map_id, None);
        world.window_taken = false;
        signal
    }

    /// [`Self::run_page`], with `starter` starting the routes of command 201 as the command
    /// runs.
    pub fn run_page_routes(
        &mut self,
        page: &ParallelPage<'_>,
        input: &ControlInput,
        world: &mut EventWorld,
        map_id: u32,
        starter: Option<RouteStarter<'_>>,
    ) -> Option<InterpreterSignal> {
        let (_, run) = self
            .runs
            .entry(page.event_id)
            .or_insert_with(|| (page.page, EventInterpreter::parallel()));
        if !run.is_running() {
            let scope = EventScope {
                map_id,
                event_id: page.event_id,
            };
            // The list is copied once, and again only when the page's differs (an edited map).
            let shared = self
                .commands
                .entry(page.event_id)
                .or_insert_with(|| Arc::new(CommandList::from(page.commands)));
            if shared.commands() != page.commands {
                *shared = Arc::new(CommandList::from(page.commands));
            }
            run.start_map_page(scope, Arc::clone(shared), page.page);
        }
        // A run with an open window resumes without presses (the window takes the answer
        // after the hero's input); a sibling still sees the press edge.
        let spent;
        let input = if run.has_prompt() {
            spent = input.without_presses();
            &spent
        } else {
            input
        };
        match resume_run_with_window(run, input, world, starter) {
            signal @ Some(
                InterpreterSignal::MapTransfer { .. }
                | InterpreterSignal::ReturnToTitle
                | InterpreterSignal::RestartGame { .. },
            ) => signal,
            _ => None,
        }
    }

    /// The IDs of the map events running a parallel page, ascending.
    pub fn running_ids(&self) -> Vec<u32> {
        self.runs
            .iter()
            .filter(|(_, (_, run))| run.is_running())
            .map(|(&id, _)| id)
            .collect()
    }

    /// [`EventInterpreter::advance_choice_window`] for every run.
    pub(crate) fn advance_choice_windows(&mut self) {
        for run in self.windows_mut() {
            if !run.choice_window_held() {
                run.advance_choice_window();
            }
        }
    }

    /// True while a map event's parallel page has a message or choice prompt open.
    pub fn has_prompt(&self) -> bool {
        self.windows().any(EventInterpreter::has_prompt)
    }

    /// Answers the open prompts of the parallel pages with `input`
    /// ([`EventInterpreter::answer_prompt`]). True if one was answered.
    pub fn answer_prompt(&mut self, input: &ControlInput, world: &mut EventWorld) -> bool {
        let mut answered = false;
        for run in self.windows_mut().filter(|run| run.has_prompt()) {
            answered |= run.answer_prompt(input, world);
        }
        answered
    }

    /// The message a map event's parallel page shows, the lowest event ID first.
    pub fn shown_message(&self) -> Option<&ShownMessage> {
        self.windows().find_map(EventInterpreter::shown_message)
    }

    /// True while map event `event_id` runs its parallel page.
    pub fn is_running(&self, event_id: u32) -> bool {
        self.runs
            .get(&event_id)
            .is_some_and(|(_, run)| run.is_running())
    }

    /// The run that has a choice prompt open, the lowest event ID first.
    pub fn choosing(&self) -> Option<&EventInterpreter> {
        self.windows().find(|run| run.choices().is_some())
    }

    /// [`Self::choosing`] for a caller that sets the prompt's cursor.
    pub fn choosing_mut(&mut self) -> Option<&mut EventInterpreter> {
        self.windows_mut().find(|run| run.choices().is_some())
    }

    /// The sound effects requested since the last call, by event ID, then
    /// oldest first.
    pub fn take_sounds(&mut self) -> Vec<SoundEffect> {
        self.windows_mut()
            .flat_map(|run| run.take_sounds())
            .collect()
    }

    /// The commands skipped since the last call, by event ID, then oldest
    /// first.
    pub fn take_unsupported(&mut self) -> Vec<UnsupportedCommand> {
        self.runs
            .values_mut()
            .flat_map(|(_, run)| run.take_unsupported())
            .collect()
    }

    /// The behavior anomalies counted since the last call, summed over the runs.
    pub fn take_anomalies(&mut self) -> AnomalyCounters {
        let mut all = AnomalyCounters::default();
        for (_, run) in self.runs.values_mut() {
            all.merge(&run.take_anomalies());
        }
        all
    }
}

// The listed common events are a scratch list the tick refills.
crate::savestate::codec::persist_struct!(ParallelCommonEvents { runs, active } skip { listed, left });
// The shared command lists are a cache: a run that starts again makes its own.
crate::savestate::codec::persist_struct!(ParallelMapEvents { runs } skip { commands, left });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common_event::CommonEvents;
    use crate::test_support::{at, command, test_common_event, triggered_common_event};
    use pretty_assertions::assert_eq;
    use wolf_parsers::{CommonEvent, EventCommand};

    /// `0x23`: parallel (always), comparison `==` unused.
    const ALWAYS: u8 = 0x23;
    /// `0x22`: parallel while `variable == value`.
    const PARALLEL_EQUAL: u8 = 0x22;
    const MAP: u32 = 1;

    fn world_with(events: &[CommonEvent]) -> EventWorld {
        EventWorld {
            common_events: CommonEvents::new(events),
            ..EventWorld::default()
        }
    }

    fn v(world: &EventWorld, n: i32) -> i32 {
        world.variables.get_int(trigger_scope(MAP), 2_000_000 + n)
    }

    /// `V[n] += by`.
    fn add(n: i32, by: i32) -> EventCommand {
        command(121, &[2_000_000 + n, by, 0, 0x100])
    }

    fn run_ticks(parallel: &mut ParallelCommonEvents, world: &mut EventWorld, ticks: u32) {
        for _ in 0..ticks {
            parallel.refresh(world, MAP);
            parallel.tick(&ControlInput::NONE, world, MAP);
        }
    }

    #[test]
    fn auto_init_runs_once_then_waits_for_good() {
        // Sample Game CE 48 "Base System Auto-Init": "If initialization is
        // already done, stop here" with C[99] >= 1, else initialize, set
        // C[99] = 1 and wait a tick.
        let init = triggered_common_event(
            48,
            ALWAYS,
            2_000_000,
            0,
            vec![
                command(111, &[1, 1_600_099, 1, 1]),
                command(401, &[1]),
                at(1, command(179, &[999_999])),
                at(2, command(180, &[999_999])),
                at(1, command(498, &[])),
                at(1, command(172, &[])),
                command(499, &[]),
                add(0, 1),
                command(121, &[1_600_099, 1, 0, 0]),
                command(180, &[1]),
            ],
        );
        let mut world = world_with(&[init]);
        let mut parallel = ParallelCommonEvents::new();
        parallel.refresh(&world, MAP);
        parallel.tick(&ControlInput::NONE, &mut world, MAP);
        assert_eq!(v(&world, 0), 1, "initialized on the first tick");
        run_ticks(&mut parallel, &mut world, 600);
        assert_eq!(v(&world, 0), 1, "C[99] kept between passes");
        assert!(parallel.is_running(48), "parked in its long wait");
        assert_eq!(world.common_selves.int(48, 99), 1);
    }

    #[test]
    fn parallel_events_loop_every_tick() {
        // No wait: one pass per tick, restarted on the next.
        let counter = triggered_common_event(1, ALWAYS, 2_000_000, 0, vec![add(0, 1)]);
        let mut world = world_with(&[counter]);
        world.variables.set_int(trigger_scope(MAP), 2_000_000, 5);
        let mut parallel = ParallelCommonEvents::new();
        run_ticks(&mut parallel, &mut world, 10);
        assert_eq!(v(&world, 0), 15, "the condition V[0] == 0 is not read");
    }

    #[test]
    fn waits_count_down_inside_a_parallel_event() {
        let pulse =
            triggered_common_event(1, ALWAYS, 2_000_000, 0, vec![add(0, 1), command(180, &[2])]);
        let mut world = world_with(&[pulse]);
        let mut parallel = ParallelCommonEvents::new();
        // Pass 1 on tick 1, the wait holds ticks 1-2, the event ends on tick 3; pass 2 on tick 4.
        let counts: Vec<i32> = (0..9)
            .map(|_| {
                parallel.refresh(&world, MAP);
                parallel.tick(&ControlInput::NONE, &mut world, MAP);
                v(&world, 0)
            })
            .collect();
        assert_eq!(counts, [1, 1, 1, 2, 2, 2, 3, 3, 3]);
    }

    #[test]
    fn parallel_events_run_while_their_condition_holds() {
        // Sample Game CE 39 "Switch Pixel Movement": parallel while its own
        // C[99] == 1. "Turn the run condition on or off when called": a call
        // with C[0] = 1 sets C[99] = 1 and C[0] = 0, so the parallel run
        // skips that branch.
        let pixel = triggered_common_event(
            39,
            PARALLEL_EQUAL,
            1_600_099,
            1,
            vec![
                command(111, &[1, 1_600_000, 1, 2]),
                command(401, &[1]),
                at(1, command(121, &[1_600_000, 0, 0, 0])),
                at(1, command(121, &[1_600_099, 1, 0, 0])),
                at(1, command(172, &[])),
                command(499, &[]),
                add(0, 1),
                command(180, &[1]),
            ],
        );
        let mut world = world_with(&[pixel]);
        let mut parallel = ParallelCommonEvents::new();
        run_ticks(&mut parallel, &mut world, 5);
        assert_eq!(v(&world, 0), 0, "not started");
        assert!(!parallel.is_running(39));

        let mut caller = EventInterpreter::new();
        caller.start(trigger_scope(MAP), &[command(210, &[500_039, 1, 1])]);
        assert_eq!(
            caller.resume(&ControlInput::NONE, &mut world),
            Some(InterpreterSignal::Completed)
        );
        assert_eq!(v(&world, 0), 0, "the call only switches it on");

        run_ticks(&mut parallel, &mut world, 6);
        assert_eq!(v(&world, 0), 3, "one pass every 2 ticks");

        // Switched off mid-pass: the pass ends, no other starts.
        world.common_selves.get_mut(39).set_int(99, 0);
        run_ticks(&mut parallel, &mut world, 6);
        assert_eq!(v(&world, 0), 3);
        assert!(!parallel.is_running(39));
        // On again.
        world.common_selves.get_mut(39).set_int(99, 1);
        run_ticks(&mut parallel, &mut world, 2);
        assert_eq!(v(&world, 0), 4);
    }

    #[test]
    fn calls_inside_parallel_events_return() {
        // CE 2 doubles its argument into the caller's V[1].
        let double = test_common_event(
            2,
            "Double",
            1,
            0,
            Some(10),
            vec![command(121, &[1_600_010, 1_600_000, 2, 0x2000])],
        );
        let caller = triggered_common_event(
            1,
            ALWAYS,
            2_000_000,
            0,
            vec![
                add(0, 1),
                command(210, &[500_002, 0x0100_0001, 2_000_000, 2_000_001]),
            ],
        );
        let mut world = world_with(&[double, caller]);
        let mut parallel = ParallelCommonEvents::new();
        run_ticks(&mut parallel, &mut world, 3);
        assert_eq!((v(&world, 0), v(&world, 1)), (3, 6));
        assert!(!parallel.is_running(2), "call-only events never start");
    }

    #[test]
    fn skipped_commands_are_reported_once_across_passes() {
        let odd = triggered_common_event(1, ALWAYS, 2_000_000, 0, vec![command(999, &[7])]);
        let mut world = world_with(&[odd]);
        let mut parallel = ParallelCommonEvents::new();
        run_ticks(&mut parallel, &mut world, 20);
        let skipped = parallel.take_unsupported();
        assert_eq!(skipped.len(), 1);
        assert_eq!(
            (skipped[0].opcode, skipped[0].common_event, skipped[0].scope),
            (999, Some(1), trigger_scope(MAP))
        );
    }

    #[test]
    fn a_running_parallel_event_stops_when_its_condition_fails() {
        // A combat action event runs in parallel while `V[3] == 1`; the battle's end
        // sets `V[3]` to 0 and the event must not go on.
        let event = triggered_common_event(
            215,
            PARALLEL_EQUAL,
            2_000_003,
            1,
            vec![add(0, 1), command(180, &[1]), add(1, 1)],
        );
        let mut world = world_with(&[event]);
        let scope = trigger_scope(MAP);
        world.variables.set_int(scope, 2_000_003, 1);
        let mut parallel = ParallelCommonEvents::new();
        parallel.refresh(&world, MAP);
        parallel.tick(&ControlInput::NONE, &mut world, MAP);
        assert_eq!(v(&world, 0), 1);
        assert!(parallel.is_running(215), "waiting a frame");
        world.variables.set_int(scope, 2_000_003, 0);
        run_ticks(&mut parallel, &mut world, 3);
        assert!(!parallel.is_running(215), "purged");
        assert_eq!((v(&world, 0), v(&world, 1)), (1, 0), "no command ran");
        // It starts over, from its first command, when the condition holds.
        world.variables.set_int(scope, 2_000_003, 1);
        parallel.refresh(&world, MAP);
        parallel.tick(&ControlInput::NONE, &mut world, MAP);
        assert_eq!(v(&world, 0), 2);
    }

    #[test]
    fn a_running_always_parallel_event_is_not_stopped() {
        let event = triggered_common_event(
            7,
            ALWAYS,
            2_000_000,
            0,
            vec![add(0, 1), command(180, &[1]), add(1, 1)],
        );
        let mut world = world_with(&[event]);
        let mut parallel = ParallelCommonEvents::new();
        run_ticks(&mut parallel, &mut world, 3);
        assert_eq!(v(&world, 1), 1, "the wait ended and the event went on");
    }

    #[test]
    fn a_parallel_event_that_loads_a_game_stops_the_ones_after_it() {
        // A poison swamp (a parallel common event) calls its game over event, whose
        // Retry loads the auto-save: the load is reported to the host, and the events after it
        // do not run in the frame (they would run on in the game that was loaded).
        let loader = triggered_common_event(
            1,
            ALWAYS,
            2_000_000,
            0,
            vec![command(220, &[1, 1]), add(0, 1)],
        );
        let after = triggered_common_event(2, ALWAYS, 2_000_000, 0, vec![add(1, 1)]);
        let mut world = world_with(&[loader, after]);
        let memory = crate::save::MemorySaves::new();
        crate::save::SaveFiles::write(
            &memory,
            "Save/SaveData01.sav",
            &crate::save::SaveData::default().to_bytes(),
        );
        world.saves = crate::save::Saves::new(std::rc::Rc::new(memory));
        let mut parallel = ParallelCommonEvents::new();
        parallel.refresh(&world, MAP);
        let signal = parallel.tick(&ControlInput::NONE, &mut world, MAP);
        assert!(matches!(signal, Some(InterpreterSignal::GameLoaded { .. })));
        assert_eq!(v(&world, 0), 0, "the load ended its event");
        assert_eq!(v(&world, 1), 0, "the later event did not run");
        assert!(
            parallel.take_unsupported().is_empty(),
            "the load is not skipped"
        );
    }
}
