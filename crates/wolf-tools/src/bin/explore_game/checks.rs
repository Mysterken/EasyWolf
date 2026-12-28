//! One engine tick under the bot, and the scene invariants checked after it.

use crate::bot::Bot;
use crate::{
    EVENT_TICK_LIMIT, GOAL_GRACE_TICKS, MapState, MapVisit, PICTURE_TEXT_PERIOD,
    RAW_ESCAPE_PREFIXES, ROUTE_TICK_LIMIT, Run, Stop, Transition,
};
use std::collections::HashSet;
use wolf_core::PictureSource;
use wolf_host::AssetLoader;
use wolf_host::engine::{EngineFault, FaultCategory};
use wolf_tools::verify_support;

impl Bot {
    /// One simulation tick, then the invariants and the map bookkeeping.
    pub(crate) fn tick(&mut self) -> Run {
        if self.failure.is_some() {
            return Err(Stop::Failure);
        }
        if self.ticks >= self.options.max_ticks {
            return Err(Stop::OutOfTicks);
        }
        self.host.step();
        self.ticks += 1;
        let counted = verify_support::anomaly_map(&self.host.take_anomalies());
        verify_support::merge_anomaly_maps(&mut self.anomalies, &counted);

        let busy = self.host.events.is_busy();
        if busy && !self.was_busy {
            self.visit_mut().events += 1;
        }
        self.was_busy = busy;
        if !busy {
            self.consecutive_key_waits = 0;
        }
        let still = !busy && !self.host.player.is_moving;
        self.idle_streak = if still { self.idle_streak + 1 } else { 0 };

        if self.host.events.map_id != self.map {
            self.changed_map();
        }
        self.check_texts();
        self.check_invariants(busy);
        if self.failure.is_some() {
            return Err(Stop::Failure);
        }
        // The last map is in: a capture waits for the scene to settle, but
        // not through a cutscene.
        match self.goal_tick {
            Some(entered)
                if self.options.save_renders.is_none()
                    || self.ticks - entered >= GOAL_GRACE_TICKS =>
            {
                self.arrived_now();
                Err(Stop::Complete)
            }
            _ => Ok(()),
        }
    }

    /// Captures the current map's frame if that has not been done.
    pub(crate) fn arrived_now(&mut self) {
        let Some(index) = self.visits.iter().position(|v| v.id == self.map) else {
            return;
        };
        if !self.visits[index].rendered {
            self.visits[index].rendered = true;
            if let Some(dir) = self.options.save_renders.clone() {
                self.capture(&dir, index);
            }
        }
        drop(self.reach());
    }

    pub(crate) fn visit_mut(&mut self) -> &mut MapVisit {
        let index = self
            .visits
            .iter()
            .position(|v| v.id == self.map)
            .expect("the current map was visited");
        &mut self.visits[index]
    }

    pub(crate) fn state(&mut self) -> &mut MapState {
        self.states.entry(self.map).or_default()
    }

    pub(crate) fn visit(&mut self, id: u32) {
        if self.visits.iter().all(|v| v.id != id) {
            self.visits.push(MapVisit {
                id,
                name: AssetLoader::map_file_name(&*self.files, id)
                    .unwrap_or_else(|| self.host.map.name.as_str().to_owned()),
                first_tick: self.ticks,
                reachable: 0,
                events: 0,
                rendered: false,
            });
            if let Some((index, Some(tilesets))) = &self.images
                && verify_support::missing_base_image(
                    index,
                    tilesets,
                    self.host.map.tileset_id as usize,
                )
                .is_some()
            {
                self.skipped_maps.push(id);
            }
        }
    }

    pub(crate) fn changed_map(&mut self) {
        let from = self.map;
        let to = self.host.events.map_id;
        let at = (self.host.player.tile_x, self.host.player.tile_y);
        self.map = to;
        self.visit(to);
        self.transitions.push(Transition {
            tick: self.ticks,
            from,
            to,
            at,
        });
        let name = self.visit_mut().name.clone();
        println!(
            "[tick {}] Map {from} -> Map {to} ({name}) at ({}, {})",
            self.ticks, at.0, at.1
        );
        self.active = None;
        self.idle_streak = 0;
        self.consecutive_key_waits = 0;
        if self.visits.len() >= self.options.max_maps {
            self.goal_tick = Some(self.ticks);
        }
    }

    /// Checks for hangs, then for the faults the host recorded since the last
    /// tick. A hang ends the run; any other fault does too, unless the run is
    /// fuzzing, which keeps going to find more.
    pub(crate) fn check_invariants(&mut self, busy: bool) {
        let routes = self.running_routes();
        self.route_streak = if busy && !routes.is_empty() {
            self.route_streak + 1
        } else {
            0
        };
        let mut hung = false;
        if self.route_streak >= ROUTE_TICK_LIMIT {
            hung = true;
            self.host.record_fault(
                FaultCategory::Hang,
                format!("route wait hung for {ROUTE_TICK_LIMIT} ticks (routes {routes:?})"),
            );
        }
        self.busy_streak = if busy { self.busy_streak + 1 } else { 0 };
        if self.busy_streak >= EVENT_TICK_LIMIT {
            hung = true;
            self.host.record_fault(
                FaultCategory::Hang,
                format!("event never ended in {EVENT_TICK_LIMIT} ticks"),
            );
        }

        // A warning (a sheet the shipped game never had) is listed in the
        // report and ends nothing.
        let new = &self.host.faults()[self.seen.faults..];
        let described: Vec<String> = new
            .iter()
            .filter(|fault| !fault.category.is_warning())
            .map(|fault| format!("{}: {}", fault.category, fault.message))
            .collect();
        self.seen.faults = self.host.faults().len();
        if described.is_empty() {
            return;
        }
        if self.options.fuzz && !hung {
            for fault in &described {
                println!(
                    "[tick {}] Map {} at ({}, {}): fault {fault}",
                    self.ticks, self.map, self.host.player.tile_x, self.host.player.tile_y
                );
            }
            return;
        }
        self.failure = Some(format!(
            "tick {}, Map {} at ({}, {}): {}",
            self.ticks,
            self.map,
            self.host.player.tile_x,
            self.host.player.tile_y,
            described.join("; ")
        ));
    }

    /// Looks at the texts on screen that were not looked at yet: the message,
    /// the choices and (every [`PICTURE_TEXT_PERIOD`] ticks) the text
    /// pictures. A text code that was not expanded is a [`FaultCategory::ScriptError`];
    /// a character no loaded font covers is a warning (the host's fonts, not
    /// the game, decide it).
    pub(crate) fn check_texts(&mut self) {
        let mut fresh: Vec<(String, String)> = Vec::new();
        let events = &self.host.events;
        let unseen = |seen: &HashSet<String>, text: &str| !text.is_empty() && !seen.contains(text);
        if let Some(message) = events.shown_message()
            && unseen(&self.checked_texts, &message.text)
        {
            fresh.push(("message".to_owned(), message.text.clone()));
        }
        if let Some(prompt) = events.interpreter.choices() {
            for option in &prompt.options {
                if unseen(&self.checked_texts, option) {
                    fresh.push(("choice".to_owned(), option.clone()));
                }
            }
        }
        if self.ticks.is_multiple_of(PICTURE_TEXT_PERIOD) {
            let shown_texts =
                events
                    .world
                    .pictures
                    .iter()
                    .filter_map(|(id, picture)| match &picture.source {
                        PictureSource::Text(text) if picture.look.opacity > 0 => {
                            Some((id, text.plain()))
                        }
                        _ => None,
                    });
            for (id, plain) in shown_texts {
                if unseen(&self.checked_texts, &plain) {
                    fresh.push((format!("text picture {id}"), plain));
                }
            }
        }
        for (what, plain) in fresh {
            if !self.checked_texts.insert(plain.clone()) {
                continue;
            }
            self.texts_checked += 1;
            if let Some(code) = RAW_ESCAPE_PREFIXES
                .iter()
                .find(|code| plain.contains(*code))
            {
                self.host.record_fault(
                    FaultCategory::ScriptError,
                    format!("{what} {plain:?} shows the text code {code} unexpanded"),
                );
            }
            let fonts = self.host.fonts.borrow();
            if !fonts.loaded_slots().is_empty() {
                let uncovered = fonts.uncovered_chars(&plain);
                if !uncovered.is_empty() {
                    let warning = format!(
                        "Map {}: {what} {plain:?} has no glyph for {uncovered:?}",
                        self.map
                    );
                    println!("[tick {}] warning: {warning}", self.ticks);
                    self.glyph_warnings.push(warning);
                }
            }
        }
    }

    /// Whether the run found anything wrong: a failed invariant, or a fault a
    /// fuzz run went on past.
    pub(crate) fn failed(&self) -> bool {
        self.failure.is_some() || self.host.faults().iter().any(|f| !f.category.is_warning())
    }

    /// The faults recorded, each once (same category and message), in the
    /// order first met, with how often it came; the warnings
    /// ([`FaultCategory::is_warning`]) are [`Self::unique_warnings`].
    pub(crate) fn unique_faults(&self) -> Vec<(&EngineFault, usize)> {
        self.unique_of(false)
    }

    /// The warnings recorded, each once.
    pub(crate) fn unique_warnings(&self) -> Vec<(&EngineFault, usize)> {
        self.unique_of(true)
    }

    pub(crate) fn unique_of(&self, warnings: bool) -> Vec<(&EngineFault, usize)> {
        let mut unique: Vec<(&EngineFault, usize)> = Vec::new();
        for fault in self
            .host
            .faults()
            .iter()
            .filter(|fault| fault.category.is_warning() == warnings)
        {
            match unique
                .iter_mut()
                .find(|(seen, _)| seen.category == fault.category && seen.message == fault.message)
            {
                Some((_, count)) => *count += 1,
                None => unique.push((fault, 1)),
            }
        }
        unique
    }

    /// The map events with a forced route running (the hero counts as 0).
    pub(crate) fn running_routes(&self) -> Vec<u32> {
        let events = &self.host.events;
        let hero = events.hero.has_forced_route().then_some(0);
        let actors = events
            .actors
            .iter()
            .filter(|actor| actor.has_forced_route())
            .filter_map(|actor| actor.event_id);
        hero.into_iter().chain(actors).collect()
    }

    // -----------------------------------------------------------------------
    // Output
    // -----------------------------------------------------------------------
}
