//! What starts a page: the touch, bump and action triggers, the marks they leave, and
//! the autorun and parallel page lookups.

use super::*;

impl EventRunner {
    /// Game.exe: an event with no graphic (no tile chip, no
    /// sheet) or passing through is "on the floor" when its tile takes a
    /// character (the tile check with direction 0, [`CollisionWorld::can_land`]
    /// on the map alone); the checks from in front, past a counter, by a
    /// bump and from the event's side pass over such an event.
    pub(super) fn on_the_floor(
        &self,
        events: &[WolfMapEvent],
        index: usize,
        map: &MapCollision<'_>,
    ) -> bool {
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
    pub(super) fn at_hero(
        &self,
        events: &[WolfMapEvent],
        player: &Player,
        triggers: &[u8],
    ) -> Vec<usize> {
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
    pub(super) fn mark_at_hero(
        &mut self,
        events: &[WolfMapEvent],
        player: &Player,
        triggers: &[u8],
    ) {
        for index in self.at_hero(events, player, triggers) {
            self.mark(index);
        }
    }

    /// Game.exe: the hero's step toward tile `target` was
    /// refused; marks every player-touch and event-touch event whose area
    /// holds it and that is not on the floor.
    pub(super) fn mark_bumped(
        &mut self,
        events: &[WolfMapEvent],
        map: &MapCollision<'_>,
        target: HalfPoint,
    ) {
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
    pub(super) fn mark_if_touching(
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
    pub(super) fn update_map_events(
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
                let before = self.actor_mark(index);
                self.move_actor(index, player, events, map, autonomous, None);
                self.record_actor_motion(index, before);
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
            self.apply_event_transfers(player, events);
            self.apply_character_effects(events);
        }
        self.scratch.parallel = shown;
        transfer
    }

    /// One frame of a parallel map event's `page` ([`ParallelMapEvents::run_page_routes`]), its
    /// command 201 routes starting as the command runs.
    pub(super) fn run_parallel_page(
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

    pub(super) fn mark(&mut self, index: usize) {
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
    pub(super) fn parallel_page<'e>(
        &self,
        index: usize,
        event: &'e WolfMapEvent,
    ) -> Option<ParallelPage<'e>> {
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

    /// Game.exe's action-key check marks
    /// every action-key event whose area holds the hero
    /// marks the first, in map order, whose area holds the position in
    /// front ([`contact::faced`]) and that is not on the floor. With none
    /// and a counter tile there (flag `0x80` on any layer), it
    /// marks the first such event past the counter instead
    /// ([`contact::past_counter`]).
    pub(super) fn mark_action_events(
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
}
