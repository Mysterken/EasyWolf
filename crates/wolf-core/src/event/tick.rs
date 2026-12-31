//! The 60 Hz tick of the map's events (`EventRunner::tick`), as Game.exe's map frame runs it:
//! one linear sequence of phases, each a method here.

use super::*;

/// Rebinds `$collision` to the map collision with the tileset a command 240 changed, when one
/// did since the host's tileset was made.
macro_rules! live_collision {
    ($runner:expr, $collision:ident) => {
        let live_tileset = $runner.live_tileset($collision);
        let live_collision = live_tileset
            .as_ref()
            .map(|tileset| MapCollision::new($collision.map, tileset));
        let $collision = live_collision.as_ref().unwrap_or($collision);
    };
}

/// The `DirectInput` codes of the arrow keys, which steer the hero as the direction buttons.
const DIK_UP: u8 = 0xC8;
const DIK_LEFT: u8 = 0xCB;
const DIK_RIGHT: u8 = 0xCD;
const DIK_DOWN: u8 = 0xD0;

/// The keys of a tick and the prompts open as it began.
struct TickKeys {
    /// What the hero, the windows and the main event read.
    control: ControlInput,
    /// What the parallel interpreters read: the same keys, and the tap walk's step as held.
    read_control: ControlInput,
    /// A parallel map event's prompt is open.
    map_prompt: bool,
    /// A parallel common event's prompt is open.
    common_prompt: bool,
    /// The main event's prompt is open: it takes its answer after the hero's input.
    prompt_open: bool,
}

impl EventRunner {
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
    /// 4. the parallel common events active since the last
    ///    [`ParallelCommonEvents::refresh`](crate::ParallelCommonEvents::refresh),
    ///    which runs before step 1 and whenever the main event is idle and
    ///    about to start the next one, never between steps 3 and 4 otherwise
    ///    (list; each
    ///    sees the tick's presses);
    /// 5. routes events gave (command 201) start, then the hero's input half
    ///    (`Self::steer_hero`), then the choice and
    ///    message windows take the tick's press:
    ///    the press that closes a window never reaches the action key;
    /// 6. pictures advance ([`crate::picture::Pictures::tick`]), so a move
    ///    started this tick takes its first step this tick; then the screen
    ///    tone and flash; then the transition of
    ///    command 162 counts down.
    pub fn tick(
        &mut self,
        player: &mut Player,
        input: &InputSnapshot,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let input = &self.with_simulated_keys(input);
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
        live_collision!(self, collision);
        let grid = self.sync_world(player, input, events, collision);
        let keys = self.tick_keys(input);
        self.world.window_taken = keys.prompt_open || keys.map_prompt || keys.common_prompt;
        let scope = trigger_scope(self.map_id);
        self.publish_event_active(scope);
        self.world.screen_shake.tick();
        self.world.map_zoom.tick();
        self.world.screen_scroll.tick();
        self.parallel.refresh(&self.world, self.map_id);
        let map_parallel = self.update_map_events(player, events, collision, &keys.read_control);
        let steering = self.hero_direction(&keys.control);
        let held = keys
            .control
            .directions
            .hero(self.character_settings.directions)
            .is_some();
        self.move_hero(player, steering, held, events, collision);
        // Game.exe's hero update copies system variable 36 and the follower shadow values
        // to the drawn shadows once a frame, after the move
        //.
        self.world.variables.latch_shadows();
        // The main event and the parallel events read the hero as this tick's movement left it.
        self.sync_hero_variables(player);
        self.refresh_map_info(player, events, collision, grid);
        self.refresh_routes_running(events);
        let signal = self.main_event_phase(&keys, player, events, collision);
        // A command 240 the main event ran changes what the rest of the tick collides with.
        live_collision!(self, collision);
        let common_parallel =
            self.after_main_event(scope, (signal.as_ref(), &keys), player, events, collision);
        // ... or one a common event's parallel interpreter ran.
        live_collision!(self, collision);
        self.apply_event_requests(player, events, collision);
        self.apply_close_message();
        let background = map_parallel.or(common_parallel);
        self.start_move_routes(player, events, collision);
        self.apply_start_requests(events);
        self.hero_input_phase(&keys, player, events, collision);
        self.end_frame(message_open_at_start);
        self.world.window_taken = false;
        if takes_the_host(signal.as_ref()) {
            signal
        } else {
            background.or(signal)
        }
    }

    /// `input` with the basic keys command 125 simulated last tick held for this one, then cleared
    /// (Game.exe adds them to the held state), the keyboard keys it simulated by code (`flags >> 28
    /// == 1`, whose arrow keys also steer), and the rebindable Confirm / Cancel / Sub keys (system
    /// variables 52..=54, `100 + DIK_*`).
    fn with_simulated_keys(&mut self, input: &InputSnapshot) -> InputSnapshot {
        let input = &self.with_pad_key_config(input);
        let simulated = std::mem::take(&mut self.world.simulated_basic_keys);
        let simulated_keys = std::mem::take(&mut self.world.simulated_keys);
        let keys = input.keys.union(&simulated_keys);
        let held = |mask: u8| simulated & mask != 0;
        let arrow = |dik: u8| simulated_keys.is_held(dik);
        let bound = |slot: u32, default: i32| {
            let code = self
                .world
                .variables
                .system
                .get(&slot)
                .copied()
                .unwrap_or(default);
            SYSTEM_KEY_CONFIG_KEYBOARD_CODES.contains(&code)
                && u8::try_from(code.saturating_sub(100)).is_ok_and(|dik| keys.is_held(dik))
        };
        let [confirm_key, cancel_key, sub_key] = DEFAULT_KEY_CONFIG_KEYBOARD;
        InputSnapshot {
            action: input.action || held(0x01) || bound(52, confirm_key),
            cancel: input.cancel || held(0x02) || bound(53, cancel_key),
            sub: input.sub || held(0x04) || bound(54, sub_key),
            down: input.down || held(0x10) || arrow(DIK_DOWN),
            left: input.left || held(0x20) || arrow(DIK_LEFT),
            right: input.right || held(0x40) || arrow(DIK_RIGHT),
            up: input.up || held(0x80) || arrow(DIK_UP),
            keys,
            ..*input
        }
    }

    /// `input` read as the game binds its pad buttons (system variables 55..=57). A key or an
    /// on-screen button keeps its meaning and its pad button moves to the bound one. A button of
    /// a controller stays itself, and means what the game binds to it: a host reads buttons 1, 2
    /// and 3 as Confirm, Cancel and Sub (or with the first two exchanged, by the player's
    /// setting), and the game's binding applies on top of that.
    fn with_pad_key_config(&self, input: &InputSnapshot) -> InputSnapshot {
        let mut button = [0_u32, 1, 2];
        for (button, slot) in button.iter_mut().zip(SYSTEM_KEY_CONFIG_PAD) {
            if let Some(&code) = self.world.variables.system.get(&slot) {
                let first = *SYSTEM_KEY_CONFIG_PAD_CODES.start();
                *button = u32::try_from(code.saturating_sub(first)).unwrap_or(*button);
            }
        }
        if button == [0, 1, 2] {
            return *input;
        }
        let bit = |index: u32| 1_u16.checked_shl(index).unwrap_or(0);
        let keyed = input.keyed_pad_buttons & input.pad_buttons & 0b111;
        let pressed = input.pad_buttons & !keyed;
        let flags = [input.action, input.cancel, input.sub];
        let from_controller = pressed & 0b111 != 0;
        let mut read = flags;
        let mut pad_buttons = pressed;
        for ((read, flag), (index, button)) in read.iter_mut().zip(flags).zip((0_u32..).zip(button))
        {
            let held = pressed & bit(button) != 0;
            *read = match usize::try_from(button).ok().and_then(|b| flags.get(b)) {
                Some(&of_button) if from_controller => of_button,
                Some(_) => flag,
                None => held || (!from_controller && flag),
            };
            if keyed & bit(index) != 0 {
                pad_buttons |= bit(button);
            }
        }
        let [action, cancel, sub] = read;
        InputSnapshot {
            action,
            cancel,
            sub,
            pad_buttons,
            ..*input
        }
    }

    /// The world's state at the tick's start: the actors, the hero's and the mouse's variables,
    /// the step units, the map information and the pictures' settings. Returns the map grid.
    fn sync_world(
        &mut self,
        player: &mut Player,
        input: &InputSnapshot,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) -> Arc<MapGrid> {
        self.sync_actors(events);
        self.world.variables.diagonal_sprites = self.character_settings.diagonal_sprites;
        self.sync_hero_variables(player);
        self.sync_mouse_variables(input);
        self.apply_step_units(player);
        let grid = self.map_grid(collision);
        self.refresh_map_info(player, events, collision, Arc::clone(&grid));
        self.world.pictures.set_next_picture_nearest(
            self.world.variables.system_var(SYSTEM_NEXT_PICTURE_NEAREST) != 0,
        );
        self.world
            .pictures
            .set_keep_erased_effects(!self.compat.erase_resets_effects);
        self.world
            .pictures
            .set_hover_includes_far_edges(!self.compat.picture_hover_excludes_far_edges);
        self.world.pictures.set_picture_box(self.compat.picture_box);
        self.world
            .pictures
            .set_show_preserves_motion(self.compat.picture_show_preserves_motion);
        self.world
            .pictures
            .set_info_max_field(self.compat.picture_info_max_field);
        self.world
            .pictures
            .set_inline_speed_overshoot(self.compat.inline_speed_overshoot);
        self.world
            .pictures
            .set_keep_erased_slots(!self.compat.erased_picture_reads_minus_one);
        grid
    }

    /// The tick's keys, with their repeats, and the prompts open as it begins.
    fn tick_keys(&mut self, input: &InputSnapshot) -> TickKeys {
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
        if !self.interpreter.choice_window_held() {
            self.interpreter.advance_choice_window();
        }
        self.parallel.advance_choice_windows();
        self.parallel_events.advance_choice_windows();
        // What the parallel interpreters read: the same keys, and the tap walk's step as held.
        // The hero, the windows and the main event keep `control`.
        let read_control = self
            .read_keys
            .advance(&self.with_walk_key(keys_in), &repeat);
        // A parallel runner with an open prompt resumes without presses (its message window
        // takes the answer after the hero's input, like the main event's); the runners
        // strip them per run, so a sibling waiting on a press still sees the edge.
        TickKeys {
            control,
            read_control,
            map_prompt: self.parallel_events.has_prompt(),
            common_prompt: self.parallel.has_prompt(),
            prompt_open: self.interpreter.has_prompt(),
        }
    }

    /// The characters' routes running now, into [`EventWorld::routes_running`].
    fn refresh_routes_running(&mut self, events: &[WolfMapEvent]) {
        let mut running = std::mem::take(&mut self.world.routes_running);
        self.routes_running_into(events, &mut running);
        self.world.routes_running = running;
    }

    /// The main event's step. An open message or choice window takes its answer after the
    /// hero's input, not here: the main event runs without the tick's presses then.
    fn main_event_phase(
        &mut self,
        keys: &TickKeys,
        player: &mut Player,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        let spent;
        let main_control = if keys.prompt_open {
            spent = keys.control.without_presses();
            &spent
        } else {
            &keys.control
        };
        self.apply_close_message();
        self.apply_main_event_abort(events);
        self.run_main_event(main_control, player, events, collision)
    }

    /// What follows the main event's step: system variable 13 again, the message flag, the
    /// requests it made, then the parallel common events (unless the main event loaded a game,
    /// which stops the frame's other interpreters). Returns their signal.
    fn after_main_event(
        &mut self,
        scope: EventScope,
        (signal, keys): (Option<&InterpreterSignal>, &TickKeys),
        player: &mut Player,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) -> Option<InterpreterSignal> {
        // Game.exe reads system variable 13 from the main event's state when a command asks, so
        // the interpreters after the main event's step see the event it just started or ended.
        self.publish_event_active(scope);
        if !self.world.message_showing_is_sampled {
            self.update_message_showing();
        }
        self.apply_event_requests(player, events, collision);
        // A load stops the frame's other interpreters.
        if matches!(signal, Some(InterpreterSignal::GameLoaded { .. })) {
            self.purge_execution_state();
            return None;
        }
        let map_id = self.map_id;
        let mut parallel = std::mem::take(&mut self.parallel);
        let common_parallel =
            self.with_route_starter(player, events, collision, |world, starter| {
                parallel.tick_routes(&keys.read_control, world, map_id, Some(starter))
            });
        self.parallel = parallel;
        // A common event's parallel interpreter loaded a game (the game over event's Retry):
        // the rest of the execution state goes like after the main event's load.
        if matches!(common_parallel, Some(InterpreterSignal::GameLoaded { .. })) {
            self.purge_execution_state();
        }
        common_parallel
    }

    /// The erase, transfer, character effect and character change requests the interpreters
    /// made.
    fn apply_event_requests(
        &mut self,
        player: &mut Player,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) {
        self.apply_erase_requests(events);
        self.apply_event_transfers(player, events);
        self.apply_character_effects(events);
        self.apply_character_changes(player, events, collision);
    }

    /// The hero's input half, then the windows' answers: the choice and message windows close
    /// on the press after the hero's input, so the closing press never reaches the action-key
    /// check, and the event goes on next tick.
    fn hero_input_phase(
        &mut self,
        keys: &TickKeys,
        player: &mut Player,
        events: &[WolfMapEvent],
        collision: &MapCollision<'_>,
    ) {
        // The next event started in the main event's step; one
        // still waiting (left over at the frame limit, or marked by a
        // parallel event) holds the hero too, as does a parallel event's open window.
        let busy = self.main_event_pending(events)
            || self.parallel_message().is_some()
            || self.parallel_events.choosing().is_some()
            || self.parallel.choosing().is_some();
        self.steer_hero(player, busy, &keys.control, events, collision);
        if keys.prompt_open {
            self.interpreter
                .answer_prompt(&keys.control, &mut self.world);
        }
        if keys.map_prompt {
            self.parallel_events
                .answer_prompt(&keys.control, &mut self.world);
        }
        if keys.common_prompt {
            self.parallel.answer_prompt(&keys.control, &mut self.world);
        }
        self.refresh_routes_running(events);
    }

    /// The frame's end: the message flag, the choice cursor variable, the pictures, the screen
    /// tone, the transition countdown (after the windows) and the camera written late.
    fn end_frame(&mut self, message_open_at_start: bool) {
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
    }
}
