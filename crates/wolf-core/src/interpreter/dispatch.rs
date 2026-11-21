//! The interpreter's dispatch loop (`EventInterpreter::resume`): one match arm per
//! event command, run until a command needs the host.

use super::*;

impl EventInterpreter {
    /// Runs commands until one needs the host: a message or choice prompt
    /// (waiting for `input` on later calls), a wait, a key wait, a transfer,
    /// the end of the event, or [`MAX_COMMANDS_PER_RESUME`] commands. While
    /// waiting, calls whose input does not answer return `None`, as do calls
    /// when no event is running.
    ///
    /// A press that answers a message, choice or key wait is spent: commands
    /// run after it in the same call see it held, not pressed.
    #[allow(
        clippy::too_many_lines,
        clippy::cognitive_complexity,
        reason = "the interpreter's dispatch loop: one match arm per Game.exe opcode over state shared by every arm (frame, scope, event), not separable without passing all of it"
    )]
    pub fn resume(
        &mut self,
        input: &ControlInput,
        world: &mut EventWorld,
    ) -> Option<InterpreterSignal> {
        // The call a route start ended goes on with the input it had spent. The caller's input is
        // borrowed: it is copied only when a press is spent (or carried) in this call.
        let mut input: Cow<'_, ControlInput> = self
            .carried_input
            .take()
            .map_or(Cow::Borrowed(input), Cow::Owned);
        let event = self.running.as_mut()?;
        // The consumed key is forgotten once it is let go.
        if event
            .consumed_key
            .is_some_and(|code| !key_input::code_is_held(&input, code))
        {
            event.consumed_key = None;
        }
        if event.is_held(&Holds::of(world)) {
            return None;
        }
        let EventWorld {
            variables,
            databases,
            common_events,
            common_selves,
            pictures,
            map_info,
            playing_bgm,
            playing_bgs,
            metrics,
            screen_tone,
            map_zoom,
            screen_shake,
            party,
            audio_requests,
            zero_volume_is_full,
            transition,
            screen_transition,
            saves,
            move_routes,
            routes_running,
            reserved_common_event,
            start_requests,
            events_move_during_main,
            mouse_polled,
            basic_key_reads,
            strings,
            text_input,
            map_event_names,
            erase_requests,
            event_transfers,
            character_effects,
            character_changes,
            key_permissions,
            text_encoding,
            choice_ignores_key_input,
            basic_keys_follow_key_input: _,
            message_showing_is_sampled: _,
            choice_hit,
            frame_step,
            close_message_request,
            screen_scroll,
            map_chip_overwrites,
            click_move,
            simulated_enter,
            simulated_basic_keys,
            tileset_request,
            tile_passability,
            loaded_save,
            no_clip: _,
            trace,
        } = world;
        // The generator the variables hold, for the commands that roll.
        let mut random = variables.random().share();
        // A message dismissed this call (or closed by `answer_prompt`) stays
        // up if a choice follows it.
        let mut dismissed = event.closed.take();
        if event.choice.is_some() {
            // No typewriter runs in this call (the runner's tick does, in
            // `answer_prompt`), so there is nothing to wait for.
            let keys = (!*choice_ignores_key_input).then_some(&key_permissions.key_input);
            let window = ChoiceWindow {
                keys,
                mouse: ChoiceMouse::of(variables, keys, choice_hit.as_ref()),
                variables,
                databases,
                typewriter_gate: false,
            };
            if !event.answer_choice(&input, &window, &mut self.sounds) {
                return None;
            }
            input = Cow::Owned(input.without_presses());
        } else if event.message.is_some() {
            if !input.confirm() {
                return None;
            }
            dismissed = event.message.take();
            input = Cow::Owned(input.without_presses());
        } else if let Some(key) = event.key_wait {
            // the wait reads the keys at the event's turn, and
            // the turn ends there, answered or not.
            if key.reads_basic_keys() {
                basic_key_reads.record(self.parallel, BasicKeyRead::Waiting);
            }
            let code = key.wait_code_except(&input, false, event.consumed_key);
            if code != 0 {
                let frame = event.frames.last_mut()?;
                let mut scope = Scope {
                    vars: variables,
                    common_selves,
                    current_common_event: frame.common_event,
                    event: event.scope,
                    dbs: databases,
                    party,
                    trace: Some(trace),
                };
                scope.set_int(key.dest, code);
                event.key_wait = None;
                event.consumed_key = key.consumes(code).then_some(code);
            }
            return None;
        } else if let Some(wait) = &event.text_wait {
            // system string 68 mirrors the box each frame;
            // the input ends, then the event goes on this frame.
            variables
                .system_strings
                .insert(SYSTEM_STRING_KEYBOARD_INPUT, text_input.typed().to_owned());
            if std::mem::take(simulated_enter) {
                text_input.simulate_enter();
            }
            let answer = text_input.take_answer()?;
            let frame = event.frames.last_mut()?;
            let mut scope = Scope {
                vars: variables,
                common_selves,
                current_common_event: frame.common_event,
                event: event.scope,
                dbs: databases,
                party,
                trace: Some(trace),
            };
            let value = match answer {
                // `\x01` bytes are dropped from the typed text.
                TextInputAnswer::Entered(text) => wait.stored.clone() + &text.replace('\u{1}', ""),
                TextInputAnswer::Cancelled => wait.stored.clone(),
            };
            store_string_result(&mut scope, wait.dest, &value);
            event.text_wait = None;
        }

        for run in 0..MAX_COMMANDS_PER_RESUME {
            // The checks run again before each command (Game.exe loops
            // back to them): a 201 or 202 wait, a 162 with "(Wait)" or a
            // 180 holds the event as soon as it is set.
            let holds = Holds {
                transition: screen_transition.holds_events(transition),
                move_routes,
                routes_running,
                frame_step: (*frame_step).max(1),
                scroll_moving: screen_scroll.is_moving(),
            };
            if run > 0 && event.is_held(&holds) {
                return None;
            }
            charge_commands(&mut self.executed, variables, 1);
            let depth = event.frames.len();
            let Some(frame) = event.frames.last_mut() else {
                if let Some(ended) = self.running.take() {
                    self.spare_frames = ended.frames;
                }
                return Some(InterpreterSignal::Completed);
            };
            let commands = Arc::clone(&frame.commands);
            let Some(command) = commands.get(frame.pc) else {
                return_from_frame(event, variables, common_selves, databases, party, trace);
                continue;
            };
            let at = frame.pc;
            frame.pc = frame.pc.saturating_add(1);
            let carried = dismissed.take();
            let location = (frame.common_event, event.scope, at);
            let mut scope = Scope {
                vars: variables,
                common_selves,
                current_common_event: frame.common_event,
                event: event.scope,
                dbs: databases,
                party,
                trace: Some(trace),
            };
            crate::crash_context::record(
                event.scope.map_id,
                event.scope.event_id,
                frame.common_event,
                at,
                command.command_type,
                depth,
            );
            if trace.is_on() {
                trace.command(&CommandTrace {
                    event: event.scope.event_id,
                    page: self.trace_page,
                    common_event: frame.common_event,
                    code: i32::try_from(command.command_type).unwrap_or(i32::MAX),
                    ip: u32::try_from(at).unwrap_or(u32::MAX),
                    args: &command.int_args,
                });
            }
            log::trace!(
                target: "wolf_vm",
                "run={} map={} evt={} ce={:?} line={} op={}",
                self.executed,
                event.scope.map_id,
                event.scope.event_id,
                frame.common_event,
                at,
                command.command_type
            );
            let supported = match command.command_type {
                OPCODE_MESSAGE => {
                    let raw = command.str_args.first().map_or("", |s| s.as_str());
                    // the face line's number goes to system
                    // variable 0 as the line is dropped.
                    if let Some(face) = face_id(raw) {
                        scope.vars.system.insert(SYSTEM_FACE_GRAPHIC_INDEX, face);
                    }
                    let message = scope.message(raw, *text_encoding, *frame_step);
                    let text = message.text.clone();
                    // System string 25 holds the text shown as Game.exe compiles it (the
                    // message controls as markers), for the game's own message window to copy.
                    scope
                        .vars
                        .set_system_string(SYSTEM_STRING_MESSAGE_TEXT, message.lines.compiled());
                    // a 101 whose next command is a 102 sets
                    // that one up at once: the message and the
                    // choice window are open together.
                    if let Some(next) = commands.get(at.saturating_add(1))
                        && next.command_type == OPCODE_CHOICES
                        && let Some(prompt) = choice_prompt(next, at.saturating_add(1), &mut scope)
                    {
                        frame.pc = at.saturating_add(2);
                        let signal = InterpreterSignal::ShowChoices {
                            choices: prompt.options.clone(),
                            cancel: prompt.cancel,
                        };
                        event.message = Some(message);
                        event.choice = Some(prompt);
                        return Some(signal);
                    }
                    event.message = Some(message);
                    return Some(InterpreterSignal::ShowMessage(text));
                }
                OPCODE_CHOICES => {
                    let Some(prompt) = choice_prompt(command, at, &mut scope) else {
                        frame.pc = jump_to_case(&commands, at, None);
                        continue;
                    };
                    let signal = InterpreterSignal::ShowChoices {
                        choices: prompt.options.clone(),
                        cancel: prompt.cancel,
                    };
                    event.message = carried;
                    event.choice = Some(prompt);
                    return Some(signal);
                }
                OPCODE_CONDITION => {
                    let target = evaluate_condition(command, &scope);
                    frame.pc = jump_to_case(&commands, at, target);
                    true
                }
                OPCODE_STRING_CONDITION => {
                    let target = evaluate_string_condition(command, &scope);
                    frame.pc = jump_to_case(&commands, at, target.flatten());
                    target.is_some()
                }
                OPCODE_VARIABLE => {
                    let done = apply_variable_operation(command, &mut scope, &mut random);
                    sync_hero_info(map_info, scope.vars);
                    done
                }
                OPCODE_STRING
                    if command.int_args.get(1).copied().unwrap_or(0) & 0x0F
                        == STRING_SOURCE_KEYBOARD =>
                {
                    match open_text_input(command, &mut scope) {
                        Some((wait, request)) => {
                            event.text_wait = Some(wait);
                            text_input.open(request);
                            *simulated_enter = false;
                            // The input holds the event from this frame on.
                            return None;
                        }
                        None => false,
                    }
                }
                OPCODE_STRING => {
                    let sources = StringSources {
                        common_events,
                        map_events: map_event_names,
                        host: strings,
                        map: map_info,
                        this_event: Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
                        pictures,
                    };
                    charge_commands(
                        &mut self.executed,
                        scope.vars,
                        string_operation_cost(command),
                    );
                    apply_string_operation(command, &mut scope, &sources)
                }
                OPCODE_KEY_INPUT => {
                    let decoded = KeyInput::decode(&command.int_args, |raw| scope.get_int(raw));
                    *mouse_polled |= decoded.as_ref().is_some_and(KeyInput::reads_mouse);
                    if let Some(key) = decoded.as_ref().filter(|key| key.reads_basic_keys()) {
                        let read = if key.wait {
                            BasicKeyRead::Waiting
                        } else {
                            BasicKeyRead::Polled
                        };
                        basic_key_reads.record(self.parallel, read);
                    }
                    match decoded {
                        // Game.exe sets the wait and returns 1; the next
                        // check reads the keys at once and
                        // ends the turn, answered or not.
                        Some(key) if key.wait => {
                            let code = key.wait_code_except(&input, true, event.consumed_key);
                            if code == 0 {
                                event.key_wait = Some(key);
                            } else {
                                scope.set_int(key.dest, code);
                                event.consumed_key = key.consumes(code).then_some(code);
                            }
                            return None;
                        }
                        Some(key) => {
                            scope.set_int(key.dest, key.poll(&input));
                            true
                        }
                        None => {
                            // Read as "no key", so polling loops go on.
                            if let Some(&dest) = command.int_args.first() {
                                scope.set_int(dest, 0);
                            }
                            false
                        }
                    }
                }
                OPCODE_VARIABLE_PLUS => {
                    let sources = InfoSources {
                        map: map_info,
                        this_event: Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
                        common_event: frame.common_event,
                        playing_bgm: *playing_bgm,
                        playing_bgs,
                        pictures,
                        metrics: metrics.get(),
                        screen: ScreenSpace::new(map_info, map_zoom),
                        mouse: input.held.mouse,
                        mouse_before: input.previous.mouse,
                    };
                    *mouse_polled |= reads_mouse_info(command);
                    let done = apply_info_operation(command, &mut scope, &sources);
                    sync_hero_info(map_info, scope.vars);
                    done
                }
                OPCODE_PICTURE => match picture_command(command, &scope, map_info.compat) {
                    Some(picture) => {
                        // A text picture takes system variable 11 as it is shown.
                        pictures.set_text_typewriter(Typewriter {
                            speed: scope.vars.system_var(SYSTEM_PICTURE_TEXT_SPEED),
                            encoding: *text_encoding,
                            frame_step: (*frame_step).max(1),
                            open_delay: 0,
                        });
                        pictures.apply_measured(picture, metrics.get());
                        true
                    }
                    None => false,
                },
                OPCODE_EFFECT => {
                    if let Some(effect) = effect_command(command, &scope, (*frame_step).max(1)) {
                        pictures.apply(effect);
                        true
                    } else if let Some(reset) = screen_effect_command(command) {
                        if reset {
                            pictures.reset_effects();
                        }
                        true
                    } else if let Some([x, y, percent, frames]) = map_zoom_command(command, &scope)
                    {
                        map_zoom.change(x, y, percent, frames);
                        true
                    } else if map_effect_ignored(command) {
                        // Another map effect type: accepted, nothing changes.
                        true
                    } else if let Some(found) =
                        character_effect_command(command, &scope, event.scope)
                    {
                        // A character that is not there takes nothing.
                        if let Some((target, effect)) = found {
                            match effect {
                                CharacterCommand::Effect(effect) => {
                                    character_effects
                                        .push(CharacterEffectRequest { target, effect });
                                }
                                CharacterCommand::Change(change) => {
                                    character_changes
                                        .push(CharacterChangeRequest { target, change });
                                }
                            }
                        }
                        true
                    } else {
                        false
                    }
                }
                OPCODE_KEY_PERMISSIONS => {
                    key_permissions.apply_with(&command.int_args, |arg| scope.get_int(arg))
                }
                OPCODE_CLICK_MOVE => {
                    // Game.exe dispatches on the top nibble of the first
                    // argument: 0 sets the click-move flags, 1 simulates a
                    // key press (the second argument is the key code, 128
                    // being Enter) and leaves the flags alone.
                    match command.int_args.first().copied() {
                        None => false,
                        Some(flags) => {
                            match flags.cast_unsigned() >> 28 {
                                0 => {
                                    *click_move = Some(flags);
                                    // Low byte is the key mask; bit 3 is no key.
                                    *simulated_basic_keys = u8::try_from(flags & 0xF7).unwrap_or(0);
                                }
                                1 => {
                                    let key = command.int_args.get(1).map(|&k| scope.get_int(k));
                                    if key == Some(KEY_CODE_ENTER) && text_input.request().is_some()
                                    {
                                        *simulated_enter = true;
                                    }
                                }
                                _ => {}
                            }
                            true
                        }
                    }
                }
                OPCODE_CHANGE_TILE_PASSABILITY => {
                    // The flags are read raw; the target resolves a variable
                    // reference. A command short of its arguments does nothing.
                    if let [raw_target, raw_flags, ..] = command.int_args.as_slice() {
                        tile_passability.change(
                            *raw_target,
                            scope.get_int(*raw_target),
                            *raw_flags,
                        );
                    }
                    true
                }
                OPCODE_CHANGE_TILESET => {
                    let tileset = command.int_args.first().map(|&raw| scope.get_int(raw));
                    *tileset_request = tileset.and_then(|id| u32::try_from(id).ok());
                    tileset_request.is_some()
                }
                OPCODE_SCREEN_SHAKE => match screen_shake_command(command, &scope) {
                    Some(ShakeCommand::Start {
                        horizontal,
                        strength,
                        speed,
                        frames,
                    }) => {
                        screen_shake.start(horizontal, strength, speed, frames);
                        true
                    }
                    Some(ShakeCommand::Stop) => {
                        screen_shake.stop();
                        true
                    }
                    None => false,
                },
                OPCODE_DATABASE => {
                    let done = apply_database_operation(command, &mut scope, map_info.compat);
                    sync_hero_info(map_info, scope.vars);
                    done
                }
                OPCODE_DB_QUERY => apply_database_operation(command, &mut scope, map_info.compat),
                OPCODE_DB_DYNAMIC_ROW => apply_dynamic_rows(command, &mut scope),
                OPCODE_DB_FILE_IO => apply_database_file_io(command, &mut scope, strings),
                OPCODE_DB_TEMP_EDIT => apply_temp_db_edit(command, &mut scope),
                OPCODE_NETWORK => {
                    // No network: the status reads 0, as when nothing was
                    // transferred.
                    if let Some(&dest) = command.int_args.get(1) {
                        scope.set_int(dest, 0);
                    }
                    true
                }
                OPCODE_TRANSFER => {
                    match transfer_signal(command, &scope, scope.databases(), map_info.map_id) {
                        // a hero transfer runs again next frame
                        // while a transition draws.
                        Some(Transfer::Move(InterpreterSignal::MapTransfer {
                            target: TRANSFER_TARGET_HERO,
                            ..
                        })) if screen_transition.is_running() => {
                            frame.pc = at;
                            return None;
                        }
                        // The handler returns 1, and a hero transfer sets the
                        // one-frame wait, which the
                        // next check spends: the turn ends here, and the event
                        // goes on next frame on the new map.
                        Some(Transfer::Move(signal)) => {
                            if let InterpreterSignal::MapTransfer {
                                target,
                                map_id,
                                x,
                                y,
                                ..
                            } = &signal
                            {
                                log::info!(
                                    target: "wolf_xfer",
                                    "Map transfer: target {target} Map {} -> Map {map_id} at half ({x}, {y})",
                                    map_info.map_id
                                );
                            }
                            if let Some(wait) = transfer_transition(command) {
                                screen_transition.start_map_transfer(transition, wait);
                            }
                            return Some(signal);
                        }
                        // A map event's move has no wait and no map change:
                        // the runner places its actor, and the next command
                        // runs at once.
                        Some(Transfer::Event(request)) => {
                            event_transfers.push(request);
                            true
                        }
                        Some(Transfer::Nobody) => true,
                        None => false,
                    }
                }
                OPCODE_SOUND => {
                    match sound_command(command, &scope, scope.databases(), *zero_volume_is_full) {
                        Some(Sound::Effect(sound)) => {
                            self.sounds.push(sound);
                            true
                        }
                        Some(Sound::Music(change, number)) => {
                            let file = match &change {
                                BgmChange::Play {
                                    file,
                                    volume,
                                    pitch,
                                    ..
                                } => {
                                    let levels = (*volume, *pitch);
                                    record_bgm_levels(
                                        scope.vars,
                                        *playing_bgm,
                                        number,
                                        file,
                                        levels,
                                    );
                                    file.clone()
                                }
                                BgmChange::Stop { .. } => String::new(),
                            };
                            record_playing_bgm(playing_bgm, scope.vars, number, &file);
                            audio_requests.push(AudioRequest::Bgm(change));
                            true
                        }
                        Some(Sound::Background(request, number)) => {
                            record_playing_bgs(playing_bgs, &request, number);
                            audio_requests.push(request);
                            true
                        }
                        Some(Sound::Request(request)) => {
                            audio_requests.push(request);
                            true
                        }
                        Some(Sound::Nothing) => true,
                        None => false,
                    }
                }
                OPCODE_SCREEN_TONE => match screen_tone_command(command, &scope) {
                    Some((flash, percent, frames)) => {
                        if flash {
                            screen_tone.flash(percent, frames);
                        } else {
                            screen_tone.change(percent, frames);
                        }
                        // Game.exe returns 1 on every path: the event
                        // goes on in the same frame.
                        true
                    }
                    None => false,
                },
                // Game.exe returns 1: the event goes on.
                OPCODE_PARTY => apply_party_command(command, &mut scope, character_changes),
                OPCODE_PREPARE_TRANSITION | OPCODE_EXECUTE_TRANSITION => {
                    let started = if command.command_type == OPCODE_PREPARE_TRANSITION {
                        screen_transition.prepare()
                    } else {
                        screen_transition.execute(transition)
                    };
                    if !started {
                        // A transition is drawing: Game.exe returns 0,
                        // and the command runs again next frame.
                        frame.pc = at;
                        return None;
                    }
                    // Started, the handler returns 1 and the event goes on
                    // A 162 with "(Wait)" holds it at the next
                    // command's check.
                    true
                }
                OPCODE_TRANSITION => match transition_command(command, &scope) {
                    Some((kind, frames, wait)) => {
                        // Game.exe stores the settings and returns 1.
                        transition.set(kind, frames, wait);
                        true
                    }
                    None => false,
                },
                OPCODE_MOVE_ROUTE => match (&command.route, command.int_args.first()) {
                    (Some(route), Some(&raw)) => {
                        if let Some(target) = route_target(scope.get_int(raw), event.scope) {
                            if route.flags & ROUTE_WAIT != 0 {
                                event.route_wait = Some(target);
                            }
                            move_routes.push(MoveRoute {
                                target,
                                route: route.clone(),
                                common_event: frame.common_event,
                            });
                            self.route_yielded = self.yield_routes;
                        }
                        // Game.exe returns 1: the event goes on, held at
                        // the next command's check by a wait.
                        true
                    }
                    _ => false,
                },
                OPCODE_WAIT_ROUTES => {
                    // Game.exe sets the flag and returns 1; the next
                    // command's check holds the event while a
                    // route runs.
                    event.all_routes_wait = true;
                    true
                }
                OPCODE_RESERVE_EVENT => match command.int_args.first() {
                    Some(&raw) => {
                        let target = scope.get_int(raw);
                        let count = common_events.len();
                        match event_target(target, frame.common_event, count) {
                            EventTarget::MapEvent(id) => start_requests.push(id),
                            EventTarget::CommonEvent(id) => *reserved_common_event = Some(id),
                            EventTarget::None => {}
                        }
                        // Game.exe returns 1 on every path.
                        true
                    }
                    None => false,
                },
                OPCODE_EVENTS_MOVE_ON | OPCODE_EVENTS_MOVE_OFF => {
                    // Game.exe returns 1: the event goes on.
                    *events_move_during_main = command.command_type == OPCODE_EVENTS_MOVE_ON;
                    true
                }
                // Game.exe returns 1, and the caller
                // steps on in the same frame.
                OPCODE_READ_SAVE => {
                    let read = read_save_command(command, &mut scope, saves);
                    if read {
                        charge_commands(&mut self.executed, scope.vars, READ_SAVE_COMMAND_COST);
                    }
                    read
                }
                OPCODE_WRITE_SAVE => {
                    // Game.exe returns 1: the event goes on.
                    if write_save_command(command, &scope, saves) {
                        charge_commands(&mut self.executed, scope.vars, WRITE_SAVE_COMMAND_COST);
                        true
                    } else {
                        false
                    }
                }
                OPCODE_SAVE_LOAD => match command.int_args[..] {
                    [SAVE_MODE_SAVE, file, ..] => {
                        let (slot, path) = save_target(&scope, file);
                        // The frame's own common self variables are in
                        // `common_selves` too.
                        let data = SaveData {
                            native_base: loaded_save.clone(),
                            events: saved_events(map_info),
                            camera: Some((
                                map_info.camera.0.saturating_mul(4),
                                map_info.camera.1.saturating_mul(4),
                            )),
                            tiles: map_tiles(map_info),
                            tileset: map_info.grid.tileset.clone(),
                            event_pages: map_info.pages.clone(),
                            cdb: databases.variable_records(),
                            pictures: Some(pictures.restorable()),
                            variables: variables.clone(),
                            common_selves: common_selves.clone(),
                            party: party.clone(),
                            map_id: map_info.map_id,
                            position: (map_info.hero.position.x / 2, map_info.hero.position.y / 2),
                            direction: map_info.hero.direction,
                            bgm_number: *playing_bgm,
                            bgm_file: variables
                                .system_string(SYSTEM_STRING_PLAYING_BGM)
                                .to_owned(),
                            bgm_levels: None,
                            bgs: playing_bgs.clone(),
                            screen_tone: Some(*screen_tone),
                            map_zoom: Some(*map_zoom),
                            bank_capacities: databases.bank_capacities(),
                            hero_opacity: None,
                            hero_move_speed: Some(map_info.hero.move_speed),
                            hero_half_tile: Some(map_info.hero.position),
                            followers: map_info.followers.clone(),
                        };
                        saves.save(slot, &path, &data);
                        // Game.exe returns 1 on every path.
                        true
                    }
                    [SAVE_MODE_LOAD, _, ..] if self.map_page => {
                        // an error window; nothing loads.
                        report(&mut self.unsupported, &mut self.reported, command, location);
                        true
                    }
                    [SAVE_MODE_LOAD, file, ..] => {
                        let (slot, path) = save_target(&scope, file);
                        // A missing save loads nothing, and the event goes
                        // on.
                        let Some(data) = saves.load(slot, &path) else {
                            continue;
                        };
                        let signal = InterpreterSignal::GameLoaded {
                            map_id: data.map_id,
                            x: data.position.0,
                            y: data.position.1,
                            direction: data.direction,
                            events: data.events.clone(),
                            tiles: data.tiles.clone(),
                            hero_opacity: data.hero_opacity,
                            hero_move_speed: data.hero_move_speed,
                            hero_half_tile: data.hero_half_tile,
                            followers: data.followers.clone(),
                        };
                        let music = load_music(&data, databases);
                        let number = data.bgm_number;
                        let sounds = load_bgs(&data);
                        data.bgs.clone_into(playing_bgs);
                        loaded_save.clone_from(&data.native_base);
                        restore_save(
                            data,
                            slot,
                            variables,
                            common_selves,
                            party,
                            databases,
                            pictures,
                            screen_tone,
                            map_zoom,
                        );
                        let (number, file) = match &music {
                            BgmChange::Play { file, .. } => (number, file.clone()),
                            BgmChange::Stop { .. } => (None, String::new()),
                        };
                        record_playing_bgm(playing_bgm, variables, number, &file);
                        audio_requests.push(AudioRequest::Bgm(music));
                        audio_requests.extend(sounds);
                        // the screen freezes and a
                        // transition (162) starts; the main event's list is
                        // cleared.
                        screen_transition.prepare();
                        screen_transition.execute(transition);
                        // A loaded game never resumes mid-command or
                        // mid-subroutine: the call stack goes with the
                        // run, and what was reserved to start next (a
                        // common event, map events) does not outlive the
                        // game that reserved it.
                        *reserved_common_event = None;
                        start_requests.clear();
                        self.purge();
                        return Some(signal);
                    }
                    _ => false,
                },
                OPCODE_WAIT => {
                    let ticks = command
                        .int_args
                        .first()
                        .map_or(0, |&raw| scope.get_int(raw));
                    // Game.exe sets the count and returns 1; the next
                    // command's check counts it down.
                    if let Ok(ticks) = u32::try_from(ticks) {
                        event.wait = ticks;
                    }
                    // A `Wait 0` sets no count, so the next command's check does
                    // not yield and execution goes on in the same frame (Game.exe
                    // yields only when the count is above 0).
                    true
                }
                OPCODE_CALL | OPCODE_CALL_BY_NAME if depth >= MAX_CALL_DEPTH => {
                    // Past the call stack's depth no frame is pushed; the
                    // command is understood, not an unsupported one.
                    true
                }
                OPCODE_CALL_BY_NAME if !named_event_exists(command, &scope, common_events) => {
                    // a name that matches no common event is
                    // passed over without an error.
                    true
                }
                OPCODE_CALL
                    if let Some(page) = map_event_call(
                        command,
                        &scope,
                        map_info,
                        Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
                    ) =>
                {
                    // A page of a map event: its commands run as a subroutine
                    // in the caller's scope. An event or page the map does
                    // not have is passed over without an error.
                    // Its `This Event` is the callee, and so is that of any
                    // common event it calls, until the frame returns.
                    if let Some((callee, commands)) = page {
                        let mut called = Frame::new(commands, None);
                        called.outer_event_id = Some(event.scope.event_id);
                        event.scope.event_id = callee;
                        event.frames.push(called);
                    }
                    true
                }
                OPCODE_CALL | OPCODE_CALL_BY_NAME => {
                    let call = call_frame(command, &scope, frame.common_event, common_events);
                    let found = call.is_some();
                    event
                        .frames
                        .extend(call.map(|call| call.enter(common_selves)));
                    found
                }
                OPCODE_ABORT => {
                    frame.pc = commands.len();
                    true
                }
                OPCODE_OVERWRITE_MAP_CHIPS => {
                    // Applied to the snapshot at once: the commands that follow
                    // in this tick read the new tiles; the host's map follows
                    // at the end of the tick.
                    if let Some(overwrite) = overwrite_command(command, &scope) {
                        Arc::make_mut(&mut map_info.grid).apply_overwrite(&overwrite);
                        map_chip_overwrites.push(overwrite);
                    }
                    command.int_args.len() >= OVERWRITE_ARGS
                }
                OPCODE_SCROLL_SCREEN => {
                    let applied = scroll_screen(command, &scope, screen_scroll);
                    // The hold starts at the next command's checks.
                    event.scroll_wait = applied == Some(true);
                    applied.is_some()
                }
                OPCODE_FORCE_CLOSE_MESSAGE => {
                    // Game.exe closes the one message window, whoever
                    // opened it: this event's is dropped here, the main
                    // event's by the runner.
                    event.message = None;
                    *close_message_request = true;
                    variables.system.insert(SYSTEM_MESSAGE_SHOWING, 0);
                    true
                }
                OPCODE_FORCE_CLOSE_CHOICE => {
                    event.choice = None;
                    event.message = None;
                    event.closed = None;
                    event.key_wait = None;
                    true
                }
                OPCODE_RETURN_TO_TITLE => {
                    // the list is cleared as an end marker
                    // does; the host restarts the game.
                    if event.text_wait.is_some() {
                        text_input.close();
                        *simulated_enter = false;
                    }
                    self.running = None;
                    return Some(InterpreterSignal::ReturnToTitle);
                }
                OPCODE_STOP_NON_PIC | OPCODE_RESUME_NON_PIC => {
                    // Game.exe only flips the flag
                    // which nothing in the core reads.
                    true
                }
                OPCODE_END_GAME => {
                    // the list is cleared as an end marker does,
                    // then the termination flag is set.
                    self.running = None;
                    return Some(InterpreterSignal::ExitGame);
                }
                OPCODE_ERASE_EVENT => match erase_command(command, &scope) {
                    Some(EraseTarget::Other(request)) => {
                        erase_requests.extend(request);
                        // Game.exe moves past the command; the turn ends.
                        return None;
                    }
                    Some(EraseTarget::This(request)) => {
                        erase_requests.push(request);
                        // The end marker, as command 172 runs it.
                        frame.pc = commands.len();
                        true
                    }
                    Some(EraseTarget::NoEvent) => {
                        // No map event to erase: Game.exe leaves the command
                        // to run again next frame (and shows an error when a
                        // common event runs it).
                        frame.pc = at;
                        report(&mut self.unsupported, &mut self.reported, command, location);
                        return None;
                    }
                    None => false,
                },
                OPCODE_JUMP_TO_LABEL => {
                    run_jump(frame, at, command, &scope);
                    true
                }
                OPCODE_LOOP => {
                    open_loop(frame, at, None);
                    true
                }
                OPCODE_LOOP_COUNT => {
                    let count = command
                        .int_args
                        .first()
                        .map_or(0, |&raw| scope.get_int(raw));
                    open_loop(frame, at, Some(count));
                    true
                }
                OPCODE_LOOP_BREAK => {
                    if let Some(open) = frame.loops.pop() {
                        frame.pc = open.end.saturating_add(1);
                    }
                    true
                }
                OPCODE_LOOP_END => {
                    close_loop(frame, at);
                    true
                }
                OPCODE_LOOP_CONTINUE => {
                    while frame.loops.last().is_some_and(|open| open.end < at) {
                        frame.loops.pop();
                    }
                    if let Some(end) = frame.loops.last().map(|open| open.end) {
                        // Leaves past the end on the last pass.
                        frame.pc = end.saturating_add(1);
                        close_loop(frame, end);
                    }
                    true
                }
                OPCODE_CASE | OPCODE_CASE_402 | OPCODE_ELSE | OPCODE_CANCEL => {
                    // The end of the case body that ran: skip the others.
                    frame.pc = jump_to_case(&commands, at, None);
                    true
                }
                OPCODE_BLANK
                | OPCODE_COMMENT
                | OPCODE_LEGACY_COMMENT
                | OPCODE_DEBUG_TEXT
                | OPCODE_CLEAR_DEBUG_TEXT
                | OPCODE_BRANCH_END
                | OPCODE_LABEL
                | OPCODE_CHECKPOINT
                | OPCODE_PRO_INIT
                | OPCODE_PRO_SAVE_THUMBNAIL
                | OPCODE_PRO_SKIP_MARKER => true,
                _ => false,
            };
            if !supported {
                report(&mut self.unsupported, &mut self.reported, command, location);
            }
            if self.route_yielded {
                self.carried_input = Some(input.into_owned());
                return None;
            }
        }
        None
    }
}
