//! The prompts and the input: messages (101), choices (102), key input (111), the key permissions
//! and the click-move flags.

use super::*;

/// A prompt or input command's step.
pub(super) fn step_prompts_and_input(
    cx: &mut Cmd<'_>,
    event: &mut RunningEvent,
    world: &mut EventWorld,
) -> Step {
    let (command, at) = (cx.command, cx.at);
    match command.command_type {
        OPCODE_MESSAGE | OPCODE_CHOICES if world.window_taken => {
            // Another event's window is open: the command runs again next update.
            if let Some(frame) = event.frames.last_mut() {
                frame.pc = cx.at;
            }
            Step::Yield(None)
        }
        OPCODE_MESSAGE => show_message(cx, event, world),
        OPCODE_CHOICES => {
            split_world!(world, cx => scope, map_info);
            let Some(prompt) = choice_prompt(command, at, &mut scope, map_info.compat) else {
                if let Some(frame) = event.frames.last_mut() {
                    frame.pc = jump_to_case(cx.commands, at, None);
                }
                return Step::Next;
            };
            let signal = InterpreterSignal::ShowChoices {
                choices: prompt.options.clone(),
                cancel: prompt.cancel,
            };
            event.message = cx.carried.take();
            event.choice = Some(prompt);
            Step::Yield(Some(signal))
        }
        OPCODE_KEY_INPUT => key_input(cx, event, world),
        OPCODE_KEY_PERMISSIONS => {
            split_world!(world, cx => scope, key_permissions);
            Step::Ran(key_permissions.apply_with(&command.int_args, |arg| scope.get_int(arg)))
        }
        OPCODE_CLICK_MOVE => Step::Ran(click_move(cx, world)),
        _ => Step::Ran(false),
    }
}

/// Command 101: the message is shown, and a choice that follows it at once opens with it.
fn show_message(cx: &Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> Step {
    let (command, at) = (cx.command, cx.at);
    split_world!(world, cx => scope, text_encoding, frame_step, map_info, said);
    let compat = map_info.compat;
    let raw = command.str_args.first().map_or("", |s| s.as_str());
    // the face line's number goes to system
    // variable 0 as the line is dropped.
    if let Some(face) = face_id(raw) {
        scope.vars.system.insert(SYSTEM_FACE_GRAPHIC_INDEX, face);
    }
    let message = scope.message(raw, (*text_encoding, *frame_step), compat);
    let text = message.text.clone();
    if !text.is_empty() {
        said.push(Said::Message(text.clone()));
    }
    let compiled = scope.compiled_message(raw);
    scope
        .vars
        .set_system_string(SYSTEM_STRING_MESSAGE_TEXT, compiled);
    // a 101 whose next command is a 102 sets
    // that one up at once: the message and the
    // choice window are open together.
    if let Some(next) = cx.commands.get(at.saturating_add(1))
        && next.command_type == OPCODE_CHOICES
        && let Some(prompt) = choice_prompt(next, at.saturating_add(1), &mut scope, compat)
    {
        if let Some(frame) = event.frames.last_mut() {
            frame.pc = at.saturating_add(2);
        }
        let signal = InterpreterSignal::ShowChoices {
            choices: prompt.options.clone(),
            cancel: prompt.cancel,
        };
        event.message = Some(message);
        event.choice = Some(prompt);
        return Step::Yield(Some(signal));
    }
    event.message = Some(message);
    Step::Yield(Some(InterpreterSignal::ShowMessage(text)))
}

/// Command 111: the keys read now, or a wait for one.
fn key_input(cx: &Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> Step {
    let command = cx.command;
    split_world!(world, cx => scope, mouse_polled, basic_key_reads);
    let decoded = KeyInput::decode(&command.int_args, |raw| scope.get_int(raw));
    *mouse_polled |= decoded.as_ref().is_some_and(KeyInput::reads_mouse);
    if let Some(key) = decoded.as_ref().filter(|key| key.reads_basic_keys()) {
        let read = if key.wait {
            BasicKeyRead::Waiting
        } else {
            BasicKeyRead::Polled
        };
        basic_key_reads.record(cx.parallel, read);
    }
    match decoded {
        // Game.exe sets the wait and the event goes on; the next check reads the keys at once and
        // ends the turn, answered or not.
        Some(key) if key.wait => {
            let code = key.wait_code_except(cx.input, true, event.consumed_key);
            if code == 0 {
                event.key_wait = Some(key);
            } else {
                scope.set_int(key.dest, code);
                event.consumed_key = key.consumes(code).then_some(code);
            }
            Step::Yield(None)
        }
        Some(key) => {
            scope.set_int(key.dest, key.poll(cx.input));
            Step::Ran(true)
        }
        None => {
            // Read as "no key", so polling loops go on.
            if let Some(&dest) = command.int_args.first() {
                scope.set_int(dest, 0);
            }
            Step::Ran(false)
        }
    }
}

/// The click-move command: Game.exe dispatches on the top nibble of the first argument: 0 sets
/// the click-move flags, 1 simulates a key press (the second argument is the key code, 128 being
/// Enter) and leaves the flags alone. The simulated key is any key code `100..=355`:
/// the next tick holds it in the keyboard for every reader, not only Enter for a
/// keyboard text input.
fn click_move(cx: &Cmd<'_>, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(
        world, cx => scope, click_move, simulated_basic_keys, simulated_keys,
        simulated_enter, text_input,
    );
    let Some(flags) = command.int_args.first().copied() else {
        return false;
    };
    match flags.cast_unsigned() >> 28 {
        0 => {
            *click_move = Some(flags);
            // Low byte is the key mask; bit 3 is no key.
            *simulated_basic_keys = u8::try_from(flags & 0xF7).unwrap_or(0);
        }
        1 => {
            let key = command.int_args.get(1).map(|&k| scope.get_int(k));
            *simulated_enter |= key == Some(KEY_CODE_ENTER) && text_input.request().is_some();
            if let Some(dik) = key.and_then(key_input::keyboard_dik) {
                simulated_keys.set(dik, true);
            }
        }
        _ => {}
    }
    true
}
