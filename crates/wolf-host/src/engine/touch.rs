//! Touch and pointer assists: taps, swipes and drags turned into game input, and the tap probe replay.

use super::*;

impl EngineHost {
    /// Whether the game has the touch-to-mouse conversion on (system variable 163, 1 at boot);
    /// the front end hands it to its [`PointerInput`] ([`PointerInput::set_touch_conversion`]).
    pub fn touch_conversion(&self) -> bool {
        self.events
            .world
            .variables
            .system_var(SYSTEM_TOUCH_TO_MOUSE)
            != 0
    }

    /// Reads a tap of the touch screen as a press, for a game whose windows
    /// ignore the mouse. True when it pressed something (at the next tick).
    ///
    /// An `EasyWolf` host option, not Game.exe's behaviour. With
    /// [`Self::tap_assist`] on, and only while variable 73 is 0 (the windows
    /// read the mouse themselves otherwise):
    /// - a tap anywhere on the game while a message is shown is a Confirm
    ///   press; the message window belongs to the game, so the tap is not
    ///   tested against its box;
    /// - with a choice window open, a tap on a row (anywhere across the window,
    ///   [`wolf_core::ChoiceHitLayout::option_at_assisted`]) puts the cursor on
    ///   it and presses Confirm, and a tap elsewhere does nothing, except while a
    ///   `\!` holds the message above the choices: the window reads no
    ///   press then, so any tap releases the hold;
    /// - a two-finger tap is a Cancel press.
    ///
    /// A two-finger tap is no Cancel press while the game reads the mouse itself (command 124
    /// this tick, or within `MOUSE_OWNERSHIP_TICKS` of the last read) and no message or choice
    /// window is open: [`PointerInput`] already shows it the right button
    /// ([`PointerInput::set_two_finger_cancel`]), and a game that reads both would cancel twice.
    ///
    /// A tap in the margins around the game ([`Tap::Margin`]) only ever advances a message
    /// (`Self::advance_message_tap`), and nothing at all with [`Self::margin_taps`] off.
    ///
    /// With no message and no choice window shown, the tap is the mouse's
    /// alone (it may walk the hero, see [`Self::tap_to_walk`]). A Confirm
    /// tap starts no walk: the message keeps the events busy, and the walk
    /// is refused while they are.
    pub fn assist_tap(&mut self, tap: Tap) -> bool {
        // A click or a tap is never delayed by the hover's cooldown.
        self.failed_probe_root = None;
        // "Two-Finger Cancel" off: the second finger means nothing to the game.
        if tap == Tap::Two && !self.two_finger_cancel {
            return false;
        }
        if self.text_entry.is_some() {
            return false;
        }
        if tap == Tap::Margin {
            return self.margin_taps && self.advance_message_tap();
        }
        // The presses of a probe found are being made: a tap adds nothing, a
        // two-finger tap cancels them and goes back.
        if self.probe_replay.is_some() {
            if tap == Tap::Two {
                self.probe_replay = None;
                self.assist_pulse.1 = true;
            }
            return true;
        }
        if tap == Tap::Two && self.mouse_takes_the_right_click() {
            return false;
        }
        // A script screen waiting for the basic keys: the touch navigation
        // mode owns the tap (no window is open then, and variable 73 only
        // concerns windows).
        if self.script_ui_active() {
            match tap {
                Tap::One(at) => self.tap_script_screen(at),
                Tap::Two => self.assist_pulse.1 = true,
                Tap::Margin => return false,
            }
            return true;
        }
        if !self.tap_assist || self.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 1 {
            return false;
        }
        match tap {
            Tap::Two => self.assist_pulse.1 = true,
            Tap::One(at) => return self.confirm_tap(at),
            Tap::Margin => return false,
        }
        true
    }

    /// Whether the game reads the mouse itself with no message or choice window open, so the
    /// right click [`PointerInput`] makes of a two-finger tap is its Cancel. An `EasyWolf` host
    /// rule, not Game.exe's behaviour.
    fn mouse_takes_the_right_click(&self) -> bool {
        (self.events.world.mouse_polled || self.mouse_hold > 0)
            && self.events.shown_message().is_none()
            && self.events.shown_choices().is_none()
    }

    /// A tap in the margins, which reads the text with no finger over it: with the tap assist on
    /// and variable 73 at 0, one Confirm while a message is shown and no choice waits for an
    /// answer (a `\!` hold above the choices is released). It names no pixel of the game, so it
    /// never picks a choice, works a script screen or walks the hero.
    fn advance_message_tap(&mut self) -> bool {
        let advances = self.tap_assist
            && self.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 0
            && self.events.shown_message().is_some()
            && (self.events.shown_choices().is_none() || self.message_awaits_confirm());
        if advances {
            self.assist_pulse.0 = true;
        }
        advances
    }

    /// A one-finger tap on a window: on a choice row it puts the cursor there (any tap while
    /// a `\!` holds the message above the choices), on a message anywhere; then it presses
    /// Confirm. `false` when the tap is not the windows'.
    fn confirm_tap(&mut self, at: (i32, i32)) -> bool {
        if self.events.shown_choices().is_some() {
            if !self.message_awaits_confirm() {
                let settings = ChoiceHitSettings::of(&self.events.world.variables);
                let row = self
                    .choice_hit_layout()
                    .and_then(|layout| layout.option_at_assisted(at, settings));
                match row {
                    Some(option) if self.events.set_choice_cursor(option) => {
                        self.record_action(StartAction::Choice(option));
                    }
                    _ => return false,
                }
            }
        } else if self.events.shown_message().is_none() {
            return false;
        }
        self.assist_pulse.0 = true;
        true
    }

    /// Whether a `\!` holds the message above the choices: the window reads no press then.
    pub(super) fn message_awaits_confirm(&self) -> bool {
        self.events
            .shown_message()
            .is_some_and(wolf_core::message::ShownMessage::awaits_confirm)
    }

    /// Whether a drag moves the cursor of a choice window ([`Self::assist_choice_drag`]): the tap
    /// assist is on, variable 73 is 0 (the finger is not the mouse), a choice window is open and
    /// no `\!` hold is above it.
    pub(super) fn choice_drag_applies(&self) -> bool {
        self.tap_assist
            && self.text_entry.is_none()
            && self.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 0
            && self.events.shown_choices().is_some()
            && !self.message_awaits_confirm()
    }

    /// Whether a script screen (a menu, a shop, a battle select) is waiting
    /// for the basic keys: the touch navigation mode is on
    /// ([`Self::touch_navigation`]) and the main event is running a read of
    /// the basic keys (command 123, a poll or a wait), with no message or
    /// choice window open. A read in a parallel event never counts, so the
    /// map where the hero walks is not a script screen.
    ///
    /// A game that also reads the mouse (command 124, now or within
    /// `MOUSE_OWNERSHIP_TICKS` of the last read) has its own click handling:
    /// it is not a script screen then, so a tap is not turned into a Confirm
    /// that would override the clicks of its buttons (the same rule as the tap
    /// walk of `Self::update_tap_to_walk`).
    ///
    /// An `EasyWolf` host rule, not Game.exe's behaviour.
    pub fn script_ui_active(&self) -> bool {
        self.touch_navigation
            && self.text_entry.is_none()
            && !self.events.world.mouse_polled
            && self.mouse_hold == 0
            && waits_for_basic_keys(&self.events)
    }

    /// A tap at `at` on a script screen. An `EasyWolf` host rule, not Game.exe's behaviour.
    ///
    /// With [`Self::probe_taps`] off it is Confirm. With it on:
    /// - inside the cursor's rectangle: Confirm;
    /// - on another reachable item: the key presses that bring the cursor there, no Confirm;
    /// - on a screen with nothing to choose ([`ProbeFailure::NothingToChoose`]: none of the four
    ///   directions changes any picture, once the screen's own animation is left out), anywhere:
    ///   Confirm. That is how a player confirms a chooser with one member, a list with one item
    ///   or a "press a key" screen. The rule is narrow on purpose: a screen whose cursor the
    ///   probe merely failed to find (a settings screen, an ambiguous or fading cursor) still
    ///   answers a key somehow, so it is not this, and a tap there must not become a Confirm of
    ///   whatever an invisible cursor stands on, a purchase for one;
    /// - anywhere else the probe cannot resolve: nothing, with the reason logged at debug level.
    ///
    /// The cursor positions come from the map of the screen when a drag built it
    /// ([`Self::assist_drag`]), else from a probe run here, in the tick that sees the tap.
    pub(super) fn tap_script_screen(&mut self, at: (i32, i32)) {
        if !self.probe_taps {
            self.assist_pulse.0 = true;
            return;
        }
        // The gap after the last press holds nothing back: a Confirm needs none, and a new path
        // waits it out in the queue.
        if !self.swipe_queue.is_empty() || self.assist_pulse != (false, false) {
            log::debug!("probe tap at {at:?}: presses are still pending; ignored");
            return;
        }
        if self.touch_map.has_nothing_to_choose(&self.events) {
            self.assist_pulse.0 = true;
            return;
        }
        if self.tap_from_map(at) {
            return;
        }
        let watch = Stopwatch::start();
        let world = MapCollision::new(&self.map, &self.tileset);
        let result = probe_tap_path(
            &self.events,
            &self.player,
            &self.map.events,
            &world,
            at,
            ProbeBudget::default(),
        );
        let spent_us = watch.elapsed_us();
        self.perf.probe_us = spent_us;
        match &result {
            ProbeResult::Found {
                keys,
                cursor,
                reader,
                ..
            } => self.start_path(keys, *cursor, reader.clone()),
            ProbeResult::AlreadyThere { .. } => self.assist_pulse.0 = true,
            ProbeResult::NotFound {
                reason: ProbeFailure::NothingToChoose,
                ..
            } => {
                log::debug!("probe tap at {at:?}: nothing to choose; Confirm");
                self.remember_nothing_to_choose();
                self.assist_pulse.0 = true;
            }
            ProbeResult::NotFound { reason, .. } => {
                log::debug!("probe tap at {at:?}: {reason}; nothing done");
            }
        }
        self.probe_log.record(result, spent_us);
    }

    /// Keeps, for the screen shown, that it has nothing to choose, unless a map of it is being
    /// built (the building would have found a cursor).
    pub(super) fn remember_nothing_to_choose(&mut self) {
        if !matches!(self.touch_map, TouchMap::Building { .. }) {
            self.touch_map = TouchMap::NothingToChoose {
                screen: ScreenSignature::of(&self.events),
            };
        }
    }

    /// A tap resolved with the map of the screen, if one is ready. True when the tap is dealt
    /// with: a Confirm, a path started, or nothing because no item holds it. A map cut short
    /// leaves a tap outside its items to a probe of its own: the item may be one it never reached.
    pub(super) fn tap_from_map(&mut self, at: (i32, i32)) -> bool {
        let Some(map) = self.touch_map.ready_for(&self.events) else {
            return false;
        };
        let Some(here) = map
            .reader()
            .read(&self.events)
            .and_then(|seat| map.index_of(seat.cursor))
        else {
            return false;
        };
        let Some(target) = map.node_at(at) else {
            if !map.is_complete() {
                return false;
            }
            log::debug!("tap at {at:?}: outside every reachable item; nothing done");
            return true;
        };
        if target == here {
            self.assist_pulse.0 = true;
            return true;
        }
        let Some(keys) = map.path(here, target) else {
            log::debug!("tap at {at:?}: no key path to the item; nothing done");
            return true;
        };
        let (cursor, reader) = (map.seat(target).cursor, map.reader().clone());
        self.start_path(&keys, cursor, reader);
        true
    }

    /// Presses `keys` on the real game, one at a time at the probe's pace, to leave the cursor
    /// on `cursor`: one haptic tick, no Confirm.
    pub(super) fn start_path(
        &mut self,
        keys: &[Swipe],
        cursor: crate::probe::ProbeCursor,
        reader: crate::probe::CursorReader,
    ) {
        self.probe_replay = ProbeReplay::start(keys, cursor, reader);
        self.replay_sounds.clear();
        if let Some(&first) = keys.first() {
            self.swipe_queue.push_back(first);
            self.haptics += 1;
        }
    }

    /// What the probes did so far.
    pub fn probe_log(&self) -> &ProbeLog {
        &self.probe_log
    }

    /// Whether the presses of a probe found are still being pressed.
    pub fn is_probe_replaying(&self) -> bool {
        self.probe_replay.is_some()
    }

    /// How many haptic ticks happened since the last call: one per swipe press queued, per
    /// selection a drag moved to another item, and per tap that moved the cursor. None for a
    /// Confirm, a tap that did nothing, or a tap that is a walk. A front end with a vibrator
    /// buzzes shortly for each; the others ignore the count.
    ///
    /// An `EasyWolf` host output, not Game.exe's behaviour.
    pub fn take_haptics(&mut self) -> u32 {
        std::mem::take(&mut self.haptics)
    }

    /// After a tick: presses the next key of a path once the screen has settled from the last.
    /// `pressed` is whether a swipe press went into this tick. The pace is the probe's own (a
    /// press, then the screen held still), so the real run follows the clone's.
    pub(super) fn advance_probe_replay(&mut self, pressed: bool) {
        let Some(mut replay) = self.probe_replay.take() else {
            return;
        };
        if !self.events.is_busy() || self.events.interpreter.has_prompt() {
            log::debug!("probe path: the screen went away");
            return;
        }
        match replay.after_tick(&self.events, pressed) {
            crate::probe::ReplayStep::Wait => {}
            crate::probe::ReplayStep::Press(key) => self.swipe_queue.push_back(key),
            crate::probe::ReplayStep::Done => {
                let landed = replay.landed(&self.events);
                if !landed {
                    // Stop and do nothing more: no key, no Confirm, and a drag presses and
                    // snaps no more until the finger is lifted.
                    log::debug!(
                        "probe path: the cursor is not at {:?}; stopped",
                        replay.cursor().at
                    );
                    self.swipe_queue.clear();
                    self.swipe_gap = false;
                    if matches!(self.drag, DragMode::Select | DragMode::Waiting) {
                        self.drag = DragMode::Ignored;
                    }
                }
                self.probe_log.note_replay(landed);
                return;
            }
        }
        self.probe_replay = Some(replay);
    }

    /// Reads a drag of the touch screen as direction presses, for a script screen waiting for
    /// the basic keys. True when presses were queued; outside such a screen the drag is dropped,
    /// so a drag on the map does nothing new. Each press is one tick of the direction, which
    /// goes through the same input as the pad buttons, so the game's own key rules apply.
    ///
    /// An `EasyWolf` host option, not Game.exe's behaviour.
    pub(crate) fn assist_swipes(&mut self, swipes: &[Swipe]) -> bool {
        if swipes.is_empty() || !self.script_ui_active() {
            return false;
        }
        self.swipe_queue.extend(swipes);
        self.haptics += u32::try_from(swipes.len()).unwrap_or(u32::MAX);
        true
    }

    /// Reads the finger dragging on the game, after every move and every lift; true when it
    /// pressed or started something. An `EasyWolf` host option, not Game.exe's behaviour.
    ///
    /// On a script screen waiting for the basic keys, with [`Self::probe_taps`] on, the highlight
    /// follows the finger, anywhere on the screen. A map of the screen's cursor positions is
    /// built on a copy of the game from the drag's first move (a few probes a tick), and then, as
    /// the finger moves:
    /// - over an item's rectangle the selection snaps to that item: the key path from where the
    ///   cursor stands is pressed (never while the path before is still being pressed);
    /// - outside every rectangle (the part of the screen with no row, or beyond the first or the
    ///   last row) nothing is pressed: the distance a finger travels in empty space is no
    ///   direction key, so a thumb resting beside a menu does not scroll it;
    /// - a finger that enters a rectangle again snaps to its item.
    ///
    /// Lifting the finger leaves the selection where it is; there is no Confirm.
    ///
    /// The mouse drags the same with its left button down. With no button down it hovers
    /// ([`PointerInput::hover_point`]): over an item of the map the selection snaps to it,
    /// outside the items nothing is pressed, and a click then lands on the item the hover chose.
    ///
    /// A list too long to explore keeps the map of the positions reached (two or more): the
    /// selection follows the finger over those. With no map because the probe failed (the screen
    /// has no cursor it can follow, a settings screen's values) the drag falls back to the stepped swipe of
    /// the touch navigation, from where the map failed, so the screen can still be steered. On a
    /// screen with nothing to choose ([`ProbeFailure::NothingToChoose`]) and while the map is
    /// being built the drag presses nothing and gives no haptic tick. With [`Self::probe_taps`]
    /// off every drag is the stepped swipe ([`Self::touch_navigation`]). Outside a script screen
    /// the drag is dropped.
    ///
    /// On a choice window (not a script screen) with the tap assist on, system variable 73 equal
    /// to 0 and no `\!` hold above it, a single finger's drag moves the cursor and never
    /// confirms (`Self::assist_choice_drag`):
    /// - over a row (the hit test the tap uses) the cursor goes to that row, with no cursor
    ///   sound, as a hover, and the distance counts from there. A finger or a mouse button
    ///   going down on a row moves the cursor there at once, before it has dragged a tap's slop,
    ///   and the mouse hovering with no button does too (without a haptic tick);
    /// - outside every row (above, below or beside the window) nothing is pressed;
    /// - one haptic tick per cursor change, none for a drag that changes nothing;
    /// - lifting leaves the cursor where it is, with no Confirm: a drifted finger makes no tap.
    ///
    /// With the tap assist off or variable 73 equal to 1 (the finger is the mouse and the window
    /// hovers natively), during a `\!` hold, with a message and no window, or on the map, the
    /// drag is dropped as before.
    pub fn assist_drag(&mut self, pointer: &mut PointerInput) -> bool {
        let step = pointer.swipe_step();
        if self.choice_drag_applies() {
            return self.assist_choice_drag(pointer, step);
        }
        if !self.script_ui_active() {
            // The game is between two reads of the keys, handling a press the drag or the
            // hover made: it goes on, its map and the travel of the finger are kept for as long
            // as the screen is the same one.
            let same_screen = matches!(
                self.drag,
                DragMode::Select | DragMode::Waiting | DragMode::Ignored
            ) && self.touch_map.screen()
                == Some(&ScreenSignature::of(&self.events));
            let dragging = pointer.dragging();
            match dragging
                .or_else(|| pointer.hover_point())
                .filter(|_| same_screen)
            {
                Some(at) => {
                    self.drag_at = Some(at);
                    pointer.take_swipes(step);
                }
                None => {
                    pointer.take_swipes(step);
                    self.drag = DragMode::Idle;
                    self.drag_at = None;
                }
            }
            return false;
        }
        let drag_at = pointer.dragging().filter(|_| self.probe_taps);
        let hover_at = pointer.hover_point().filter(|_| self.probe_taps);
        let Some(at) = drag_at else {
            let Some(at) = hover_at else {
                // Not a drag (a click or tap in the making, a lift), or the stepped swipe is all
                // there is.
                self.drag = DragMode::Idle;
                self.drag_at = None;
                let swipes = pointer.take_swipes(step);
                return self.assist_swipes(&swipes);
            };
            return self.assist_hover(pointer, step, at);
        };
        self.drag_at = Some(at);
        if self.drag == DragMode::Idle {
            self.begin_drag();
        }
        match self.drag {
            DragMode::Select => {
                // Read by place: over an item the selection snaps to it, and the distance counts
                // from here. Outside every item nothing is pressed.
                pointer.restart_swipes();
                self.touch_map
                    .ready_for(&self.events)
                    .is_some_and(|map| map.node_at(at).is_some())
            }
            // No map could be built: the drag is stepped by distance instead.
            DragMode::Ignored if matches!(self.touch_map, TouchMap::Failed { .. }) => {
                let swipes = pointer.take_swipes(step);
                self.assist_swipes(&swipes)
            }
            // The travel of the finger is no direction key: a screen with nothing to choose, a
            // map that is still being built, or a path that missed on a mapped screen is not
            // stepped.
            DragMode::Ignored | DragMode::Waiting => {
                pointer.take_swipes(step);
                false
            }
            DragMode::Idle => false,
        }
    }

    /// The mouse hovers over a script screen (an `EasyWolf` host rule): the screen's map is built
    /// as for a drag, and over an item the selection snaps to it ([`Self::drive_drag_select`]).
    /// Nothing is stepped by distance, hovering outside the items presses nothing. True when the
    /// pointer is over an item of a map that is ready.
    pub(super) fn assist_hover(
        &mut self,
        pointer: &mut PointerInput,
        step: i32,
        at: (i32, i32),
    ) -> bool {
        // Steps of a drag that ended are not hover's.
        pointer.take_swipes(step);
        self.drag_at = Some(at);
        if self.drag == DragMode::Idle {
            if self.probe_cooling_down() {
                return false;
            }
            self.begin_drag();
        }
        if self.drag != DragMode::Select {
            return false;
        }
        self.touch_map
            .ready_for(&self.events)
            .is_some_and(|map| map.node_at(at).is_some())
    }

    /// The finger or mouse on a choice window: it moves the cursor and never confirms.
    /// The cursor goes where the finger lands or the mouse hovers (a finger or a button down is
    /// a haptic tick, a hover is silent) and follows it from row to row; outside the rows nothing
    /// is pressed. A press that slides to another row is no tap any more: lifting leaves that row
    /// selected. True when the cursor moved.
    pub(super) fn assist_choice_drag(&mut self, pointer: &mut PointerInput, step: i32) -> bool {
        self.drag = DragMode::Idle;
        self.drag_at = None;
        let dragging = pointer.dragging();
        let touching = pointer.touch_point();
        let Some(at) = dragging.or(touching).or_else(|| pointer.hover_point()) else {
            // A lift, a long press, a mouse off the game: nothing to follow; the travel counts
            // from here.
            self.choice_touch_row = None;
            pointer.take_swipes(step);
            return false;
        };
        let settings = ChoiceHitSettings::of(&self.events.world.variables);
        let row = self
            .choice_hit_layout()
            .and_then(|layout| layout.option_at_assisted(at, settings));
        if touching.is_none() {
            self.choice_touch_row = None;
        } else {
            match self.choice_touch_row {
                None => self.choice_touch_row = Some(row),
                Some(landed) if row.is_some() && row != landed => {
                    pointer.cancel_tap();
                    self.choice_touch_row = Some(row);
                }
                Some(_) => {}
            }
        }
        if let Some(option) = row {
            // Read by place: the cursor goes to the row, as a hover, and the distance counts
            // again from where the finger leaves it.
            pointer.restart_swipes();
            let before = self.events.shown_choices().map(|prompt| prompt.cursor);
            if before == Some(option) || !self.events.set_choice_cursor(option) {
                return false;
            }
            if touching.is_some() {
                self.haptics += 1;
            }
            return true;
        }
        // Outside the rows the travel of the finger presses nothing: a thumb moving in empty space
        // does not scroll the window.
        pointer.take_swipes(step);
        false
    }

    /// A drag starts on a script screen: picks how it is read, building the map if there is none.
    pub(super) fn begin_drag(&mut self) {
        // The player has taken over from a path a tap started.
        self.probe_replay = None;
        let screen = ScreenSignature::of(&self.events);
        let known = self.touch_map.screen() == Some(&screen);
        self.drag = match &self.touch_map {
            TouchMap::Ready { .. } if known => DragMode::Select,
            TouchMap::Failed { .. } if known => DragMode::Ignored,
            TouchMap::NothingToChoose { .. } if known => DragMode::Ignored,
            TouchMap::Building { .. } if known => DragMode::Waiting,
            _ => {
                let world = MapCollision::new(&self.map, &self.tileset);
                match Explorer::start(
                    &self.events,
                    &self.player,
                    &self.map.events,
                    &world,
                    None,
                    ProbeBudget::for_map(),
                ) {
                    Ok(explorer) => {
                        self.touch_map = TouchMap::Building {
                            screen,
                            explorer: Box::new(explorer),
                        };
                        DragMode::Waiting
                    }
                    Err(failure) if failure.reason == ProbeFailure::NothingToChoose => {
                        log::debug!("drag: nothing to choose; the drag is ignored");
                        self.touch_map = TouchMap::NothingToChoose { screen };
                        DragMode::Ignored
                    }
                    Err(failure) => {
                        log::debug!("drag: no map ({}); the drag is stepped", failure.reason);
                        self.touch_map = TouchMap::Failed { screen };
                        self.note_failed_probe();
                        DragMode::Ignored
                    }
                }
            }
        };
    }

    /// The probe of the running screen's map failed: a hover leaves the screen alone for a while
    /// ([`FAILED_PROBE_COOLDOWN_TICKS`]).
    pub(super) fn note_failed_probe(&mut self) {
        self.failed_probe_root = Some((
            self.events.interpreter.root_common_event(),
            FAILED_PROBE_COOLDOWN_TICKS,
        ));
    }

    /// Whether a hover must not start a probe now: the last one failed on this very screen's
    /// common event a moment ago, and no map is held for the screen shown.
    pub(super) fn probe_cooling_down(&self) -> bool {
        self.failed_probe_root
            .is_some_and(|(root, _)| root == self.events.interpreter.root_common_event())
            && matches!(self.touch_map, TouchMap::None | TouchMap::Failed { .. })
    }

    /// After a tick: a few more probes of the map being built, within a share of the frame. The
    /// map is dropped once the screen's pictures change in kind.
    pub(super) fn advance_touch_map(&mut self) {
        let root = self.events.interpreter.root_common_event();
        if let Some((failed_root, remaining)) = &mut self.failed_probe_root {
            if *failed_root != root || *remaining <= 1 {
                self.failed_probe_root = None;
            } else {
                *remaining -= 1;
            }
        }
        let stale = self
            .touch_map
            .screen()
            .is_some_and(|screen| *screen != ScreenSignature::of(&self.events));
        // Only a change of the screen drops the map: between two reads of the keys the game is
        // busy with a press, and the screen is the same.
        if stale {
            self.touch_map = TouchMap::None;
            self.drag = DragMode::Idle;
            return;
        }
        let TouchMap::Building { screen, explorer } = &mut self.touch_map else {
            return;
        };
        let watch = Stopwatch::start();
        let world = MapCollision::new(&self.map, &self.tileset);
        let mut outcome = Explored::More;
        for _ in 0..MAP_PROBES_PER_TICK {
            outcome = explorer.step(&self.map.events, &world, 1);
            let over_time = watch
                .elapsed_us()
                .is_some_and(|us| us >= MAP_TICK_BUDGET_US);
            if outcome != Explored::More || over_time {
                break;
            }
        }
        let screen = screen.clone();
        if outcome == Explored::More {
            return;
        }
        let TouchMap::Building { explorer, .. } =
            std::mem::replace(&mut self.touch_map, TouchMap::None)
        else {
            return;
        };
        let map = explorer.into_map();
        log::debug!(
            "drag map: {} positions, {} probes, {} ticks, complete {}",
            map.len(),
            map.probes,
            map.ticks,
            map.is_complete()
        );
        // A list too long for the budget keeps what was found, if that is a choice at all.
        let usable = match outcome {
            Explored::Complete => map.is_complete(),
            Explored::OutOfBudget => map.len() >= 2,
            Explored::More | Explored::Found(_) => false,
        };
        if usable {
            self.touch_map = TouchMap::Ready {
                screen,
                map: Box::new(map),
            };
            if self.drag == DragMode::Waiting {
                self.drag = DragMode::Select;
            }
        } else {
            self.touch_map = TouchMap::Failed { screen };
            self.note_failed_probe();
            if self.drag == DragMode::Waiting {
                self.drag = DragMode::Ignored;
            }
        }
    }

    /// After a tick, while a drag selects: when the finger is on an item other than the one the
    /// cursor stands on, and the presses before are all made and the screen has settled, queues
    /// the key path to it. The cursor is read from the real game, so the next path starts from
    /// where it really is.
    pub(super) fn drive_drag_select(&mut self) {
        if self.drag != DragMode::Select
            || self.probe_replay.is_some()
            || !self.swipe_queue.is_empty()
            || self.swipe_gap
        {
            return;
        }
        let Some(at) = self.drag_at else {
            return;
        };
        let Some(map) = self.touch_map.ready_for(&self.events) else {
            return;
        };
        let Some(target) = map.node_at(at) else {
            return;
        };
        let Some(here) = map
            .reader()
            .read(&self.events)
            .and_then(|seat| map.index_of(seat.cursor))
        else {
            return;
        };
        if here == target {
            return;
        }
        let Some(keys) = map.path(here, target) else {
            return;
        };
        let (cursor, reader) = (map.seat(target).cursor, map.reader().clone());
        self.start_path(&keys, cursor, reader);
    }

    /// Whether a script screen is still up although it reads no key this tick: the main event
    /// runs, with no text entry and no window open.
    pub(super) fn script_screen_alive(&self) -> bool {
        self.touch_navigation
            && self.text_entry.is_none()
            && self.events.is_busy()
            && !self.events.interpreter.has_prompt()
    }

    /// The swipe press for this tick, if any: one per two ticks, and none once the script screen
    /// has gone (a press on the map would walk).
    ///
    /// A script screen is often busy for a tick or two after a press, moving its cursor, and reads
    /// no key then ([`Self::script_ui_active`] is false): the presses queued wait for it to read
    /// the keys again instead of being dropped, so a drag that made several at once is pressed in
    /// full. They go once the screen is gone (the event ended, a window opened), or after
    /// [`SWIPE_PATIENCE`] ticks of waiting for a screen that reads no key (a cut scene).
    pub(super) fn next_swipe_press(&mut self) -> Option<Swipe> {
        if !self.script_ui_active() {
            self.swipe_stall += 1;
            if !self.script_screen_alive() || self.swipe_stall > SWIPE_PATIENCE {
                self.swipe_queue.clear();
                self.swipe_gap = false;
            }
            return None;
        }
        self.swipe_stall = 0;
        if std::mem::take(&mut self.swipe_gap) {
            return None;
        }
        let swipe = self.swipe_queue.pop_front()?;
        self.swipe_gap = true;
        Some(swipe)
    }
}
