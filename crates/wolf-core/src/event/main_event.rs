//! The main event's lifecycle: run, start the next marked page, resume, end, and the
//! autorun and common event starts.

use super::*;

impl EventRunner {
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
    pub(super) fn run_main_event(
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
    pub(super) fn start_next(
        &mut self,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<Option<InterpreterSignal>> {
        self.apply_erase_requests(events);
        self.apply_event_transfers(player, events);
        self.apply_character_effects(events);
        self.apply_start_requests(events);
        self.parallel.refresh(&self.world, self.map_id);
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
                self.show_facing(index, event.id);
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

    /// [`Self::resume_main_routes`], then marks the window taken if the main event is left with
    /// one open.
    pub(super) fn resume_main_event(
        &mut self,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let signal = self.resume_main_routes(control, player, events, map);
        self.world.window_taken |= self.interpreter.has_prompt();
        signal
    }

    /// [`EventInterpreter::resume`] for the main event, with each command 201 starting its
    /// route before the next command runs (Game.exe's setter runs the route's first pass before
    /// it returns): the interpreter ends its call after the command, the routes start
    /// ([`Self::start_routes_now`]) and the call goes on.
    fn resume_main_routes(
        &mut self,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        // Game.exe reports system variable 13 as 1 as soon as the main event runs: an event just
        // started (an autorun's first frame included) already reads 1 from its first command.
        self.publish_event_active(trigger_scope(self.map_id));
        // A loop of 201s must still end the tick: past the limit the rest queues as before.
        for _ in 0..MAX_COMMANDS_PER_RESUME {
            match self.interpreter.resume_to_route(control, &mut self.world) {
                RouteResume::Done(signal) => return signal,
                RouteResume::RouteStarted => self.start_routes_now(player, events, map),
            }
        }
        self.interpreter.resume(control, &mut self.world)
    }

    /// Unwinds the Main Event's whole call stack when a parallel interpreter's Pro skip marker
    /// (1002) asked for it ([`EventWorld::abort_main_event`]): the interpreter goes idle, so
    /// the next start (a skip-recovery autorun common event) runs at once.
    pub(super) fn apply_main_event_abort(&mut self, events: &[WolfMapEvent]) {
        if !std::mem::take(&mut self.world.abort_main_event) {
            return;
        }
        let scope = self.interpreter.scope();
        self.interpreter.purge();
        self.end_main_event(scope, events);
    }

    /// The marks command 211 asked for: each named map event that shows a
    /// page (a page's command list always holds Game.exe's end marker) and
    /// is not being erased is marked to start.
    pub(super) fn apply_start_requests(&mut self, events: &[WolfMapEvent]) {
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
    pub(super) fn end_main_event(&mut self, scope: Option<EventScope>, events: &[WolfMapEvent]) {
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
            self.show_facing(index, id);
        }
    }

    /// Lets the rest of the tick's scripts read the way map event `event_id`, actor `index`,
    /// faces now. The map information was taken before the main event turned it.
    fn show_facing(&mut self, index: usize, event_id: u32) {
        if self.compat.scripts_read_start_facing
            && let Some(actor) = self.actors.get(index)
        {
            self.world
                .map_info
                .show_event_direction(event_id, numpad_digit(actor.body.facing));
        }
    }

    /// Starts the first autorun common event (by ID) whose condition holds as
    /// the main event, and runs it until it first needs the host. `None` if
    /// none starts; else the signal it gave. While its condition holds it
    /// starts again each time it ends, and the player stays put.
    pub(super) fn start_autorun(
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
    pub(super) fn autorun_common_event(&self) -> Option<&Arc<CommonEventDef>> {
        let scope = trigger_scope(self.map_id);
        let world = &self.world;
        world.common_events.triggered().find(|event| {
            event.trigger == Trigger::Autorun
                && event.may_start(&world.variables, &world.common_selves, scope)
        })
    }

    /// True while the main event runs or has one to start next: a marked
    /// event, an autorun page or an autorun common event.
    pub(super) fn main_event_pending(&self, events: &[WolfMapEvent]) -> bool {
        self.interpreter.is_running()
            || self.find_marked_event(events).is_some()
            || self.autorun_common_event().is_some()
    }

    /// Runs `event`'s active page until it first needs the host.
    pub(super) fn start(
        &mut self,
        event: &WolfMapEvent,
        control: &ControlInput,
        player: &mut Player,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let scope = EventScope {
            map_id: self.map_id,
            event_id: event.id,
        };
        let page = self
            .shown_page_index(event)
            .and_then(|index| Some((index, event.pages.get(index)?)));
        match page {
            Some((index, page)) => self.interpreter.start_map_page(
                scope,
                Arc::new(CommandList::from(page.commands.as_slice())),
                index,
            ),
            None => self.interpreter.start(scope, &[]),
        }
        self.resume_main_event(control, player, events, map)
    }
}
