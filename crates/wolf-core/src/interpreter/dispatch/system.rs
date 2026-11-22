//! The system and the saves: reading and writing save data, saving and loading the game, the
//! return to the title, the end of the game, the non-picture stop flag and the forced close of
//! the message and choice windows.

use super::*;

/// A system or save command's step.
pub(super) fn step_system_and_save(
    cx: &mut Cmd<'_>,
    event: &mut RunningEvent,
    world: &mut EventWorld,
) -> Step {
    let command = cx.command;
    match command.command_type {
        // Game.exe returns 1, and the caller
        // steps on in the same frame.
        OPCODE_READ_SAVE => {
            split_world!(world, cx => scope, saves);
            let read = read_save_command(command, &mut scope, saves);
            if read {
                charge_commands(cx.executed, scope.vars, READ_SAVE_COMMAND_COST);
            }
            Step::Ran(read)
        }
        OPCODE_WRITE_SAVE => {
            split_world!(world, cx => scope, saves);
            // Game.exe returns 1: the event goes on.
            let written = write_save_command(command, &scope, saves);
            if written {
                charge_commands(cx.executed, scope.vars, WRITE_SAVE_COMMAND_COST);
            }
            Step::Ran(written)
        }
        OPCODE_SAVE_LOAD => save_or_load(cx, world),
        OPCODE_FORCE_CLOSE_MESSAGE => {
            // Game.exe closes the one message window, whoever
            // opened it: this event's is dropped here, the main
            // event's by the runner.
            event.message = None;
            world.close_message_request = true;
            world.variables.system.insert(SYSTEM_MESSAGE_SHOWING, 0);
            Step::Ran(true)
        }
        OPCODE_FORCE_CLOSE_CHOICE => {
            event.choice = None;
            event.message = None;
            event.closed = None;
            event.key_wait = None;
            Step::Ran(true)
        }
        OPCODE_RETURN_TO_TITLE => {
            // the list is cleared as an end marker
            // does; the host restarts the game.
            if event.text_wait.is_some() {
                world.text_input.close();
                world.simulated_enter = false;
            }
            Step::Ended(InterpreterSignal::ReturnToTitle)
        }
        // Game.exe only flips the flag
        // which nothing in the core reads.
        OPCODE_STOP_NON_PIC | OPCODE_RESUME_NON_PIC => Step::Ran(true),
        // the list is cleared as an end marker does,
        // then the termination flag is set.
        OPCODE_END_GAME => Step::Ended(InterpreterSignal::ExitGame),
        _ => Step::Ran(false),
    }
}

/// Command 220's save and load modes.
fn save_or_load(cx: &mut Cmd<'_>, world: &mut EventWorld) -> Step {
    match cx.command.int_args[..] {
        [SAVE_MODE_SAVE, file, ..] => {
            save_game(cx, world, file);
            // Game.exe returns 1 on every path.
            Step::Ran(true)
        }
        [SAVE_MODE_LOAD, _, ..] if cx.map_page => {
            // an error window; nothing loads.
            cx.report();
            Step::Ran(true)
        }
        [SAVE_MODE_LOAD, file, ..] => load_game(cx, world, file),
        _ => Step::Ran(false),
    }
}

/// Saves the game into the slot `file` names.
fn save_game(cx: &Cmd<'_>, world: &mut EventWorld, file: i32) {
    split_world!(
        world, cx => scope,
        saves, loaded_save, map_info, pictures, playing_bgm, playing_bgs, screen_tone, map_zoom,
    );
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
        cdb: scope.dbs.variable_records(),
        pictures: Some(pictures.restorable()),
        variables: scope.vars.clone(),
        common_selves: scope.common_selves.clone(),
        party: scope.party.clone(),
        map_id: map_info.map_id,
        position: (map_info.hero.position.x / 2, map_info.hero.position.y / 2),
        direction: map_info.hero.direction,
        bgm_number: *playing_bgm,
        bgm_file: scope
            .vars
            .system_string(SYSTEM_STRING_PLAYING_BGM)
            .to_owned(),
        bgm_levels: None,
        bgs: playing_bgs.clone(),
        screen_tone: Some(*screen_tone),
        map_zoom: Some(*map_zoom),
        bank_capacities: scope.dbs.bank_capacities(),
        hero_opacity: None,
        hero_move_speed: Some(map_info.hero.move_speed),
        hero_half_tile: Some(map_info.hero.position),
        followers: map_info.followers.clone(),
    };
    saves.save(slot, &path, &data);
}

/// Loads the game from the slot `file` names: a missing save loads nothing, and the event goes
/// on.
fn load_game(cx: &Cmd<'_>, world: &mut EventWorld, file: i32) -> Step {
    split_world!(
        world, cx => scope,
        saves, loaded_save, pictures, playing_bgm, playing_bgs, screen_tone, map_zoom,
        audio_requests, screen_transition, transition, reserved_common_event, start_requests,
    );
    let (slot, path) = save_target(&scope, file);
    let Some(data) = saves.load(slot, &path) else {
        return Step::Next;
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
    let music = load_music(&data, scope.dbs);
    let number = data.bgm_number;
    let sounds = load_bgs(&data);
    data.bgs.clone_into(playing_bgs);
    loaded_save.clone_from(&data.native_base);
    let Scope {
        vars,
        common_selves,
        party,
        dbs,
        ..
    } = scope;
    restore_save(
        data,
        slot,
        vars,
        common_selves,
        party,
        dbs,
        pictures,
        screen_tone,
        map_zoom,
    );
    let (number, file) = match &music {
        BgmChange::Play { file, .. } => (number, file.clone()),
        BgmChange::Stop { .. } => (None, String::new()),
    };
    record_playing_bgm(playing_bgm, vars, number, &file);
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
    Step::Loaded(signal)
}
