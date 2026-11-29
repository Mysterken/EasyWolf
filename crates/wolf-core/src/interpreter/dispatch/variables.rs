//! The variables and the databases: the conditions (111, 112), the variable, string and
//! information operations (121, 122, 124), the database commands (250, 251 and the dynamic and
//! file ones), the network status and the party.

use super::*;

/// A variable or database command's step.
pub(super) fn step_variables_and_db(
    cx: &mut Cmd<'_>,
    event: &mut RunningEvent,
    world: &mut EventWorld,
) -> Step {
    let (command, at) = (cx.command, cx.at);
    match command.command_type {
        OPCODE_CONDITION | OPCODE_STRING_CONDITION => {
            split_world!(world, cx => scope, map_info);
            let (target, known) = if command.command_type == OPCODE_CONDITION {
                (evaluate_condition(command, &scope), true)
            } else {
                let target = evaluate_string_condition(command, &scope, map_info.compat);
                (target.flatten(), target.is_some())
            };
            if let Some(frame) = event.frames.last_mut() {
                frame.pc = jump_to_case(cx.commands, at, target);
            }
            Step::Ran(known)
        }
        OPCODE_STRING
            if command.int_args.get(1).copied().unwrap_or(0) & 0x0F == STRING_SOURCE_KEYBOARD =>
        {
            split_world!(world, cx => scope, text_input, simulated_enter);
            let Some((wait, request)) = open_text_input(command, &mut scope) else {
                return Step::Ran(false);
            };
            event.text_wait = Some(wait);
            text_input.open(request);
            *simulated_enter = false;
            // The input holds the event from this frame on.
            Step::Yield(None)
        }
        OPCODE_STRING => Step::Ran(string_operation(cx, event, world)),
        OPCODE_VARIABLE_PLUS => Step::Ran(info_operation(cx, event, world)),
        _ => Step::Ran(variables_and_db(cx, world)),
    }
}

/// The variable and database operations that change the variables in place.
fn variables_and_db(cx: &mut Cmd<'_>, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(world, cx => scope, map_info, strings, character_changes);
    // Commands 255 and 257 (`TempDB`) came with Ver 3.50: older data's are unknown commands.
    if matches!(command.command_type, OPCODE_DB_QUERY | OPCODE_DB_TEMP_EDIT)
        && !map_info.compat.string_cut_regex_and_temp_db_enabled
    {
        return false;
    }
    match command.command_type {
        OPCODE_VARIABLE => {
            let done = apply_variable_operation(command, &mut scope, cx.random, map_info.compat);
            sync_hero_info(map_info, scope.vars);
            done
        }
        OPCODE_DATABASE | OPCODE_DB_QUERY => {
            let mut miss = false;
            let done = apply_database_operation(command, &mut scope, map_info.compat, &mut miss);
            if command.command_type == OPCODE_DATABASE {
                sync_hero_info(map_info, scope.vars);
            }
            if miss {
                cx.anomalies.record(BehaviorAnomaly::DatabaseLookupMiss);
            }
            done
        }
        OPCODE_DB_DYNAMIC_ROW => {
            let done = apply_dynamic_rows(command, &mut scope);
            // With its five arguments, a command that did nothing found no such type.
            if !done && command.int_args.len() >= 5 {
                cx.anomalies.record(BehaviorAnomaly::DatabaseLookupMiss);
            }
            done
        }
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
        // Game.exe returns 1: the event goes on.
        OPCODE_PARTY => apply_party_command(command, &mut scope, character_changes),
        _ => false,
    }
}

/// Command 122 (but its keyboard input): a string operation, charged by its cost.
fn string_operation(cx: &mut Cmd<'_>, event: &RunningEvent, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(world, cx => scope, common_events, map_event_names, strings, map_info, pictures);
    let sources = StringSources {
        common_events,
        map_events: map_event_names,
        host: strings,
        map: map_info,
        this_event: Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
        pictures,
    };
    // An operation the data's era does not know changes nothing.
    if !string_operation_in_era(command, map_info.compat) {
        return false;
    }
    charge_commands(cx.executed, scope.vars, string_operation_cost(command));
    apply_string_operation(command, &mut scope, &sources)
}

/// Command 124: an information read (the map, the events, the pictures, the sound, the mouse).
fn info_operation(cx: &mut Cmd<'_>, event: &RunningEvent, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(
        world, cx => scope,
        map_info, playing_bgm, playing_bgs, pictures, metrics, map_zoom, mouse_polled,
    );
    // Only a picture query measures; the host takes the font size for it.
    if reads_picture_info(command)
        && let Some(metrics) = metrics.get()
    {
        metrics.set_base_font_size(
            u32::try_from(scope.vars.system_var(SYSTEM_BASE_FONT_SIZE)).unwrap_or(0),
        );
    }
    let sources = InfoSources {
        map: map_info,
        this_event: Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
        common_event: cx.common_event,
        playing_bgm: *playing_bgm,
        playing_bgs,
        pictures,
        metrics: metrics.get(),
        screen: ScreenSpace::new(map_info, map_zoom),
        mouse: cx.input.held.mouse,
        mouse_before: cx.input.previous.mouse,
        anomalies: Cell::default(),
    };
    *mouse_polled |= reads_mouse_info(command);
    let done = apply_info_operation(command, &mut scope, &sources);
    let anomalies = sources.anomalies.get();
    sync_hero_info(map_info, scope.vars);
    cx.anomalies.merge(&anomalies);
    done
}
