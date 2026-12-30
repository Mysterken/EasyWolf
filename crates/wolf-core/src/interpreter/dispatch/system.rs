//! The system and the saves: reading and writing save data, saving and loading the game, the
//! return to the title, the end of the game, the non-picture stop flag and the forced close of
//! the message and choice windows.

use super::*;
use crate::SYSTEM_PANORAMA_NUMBER;
use crate::screen_mask::{CharacterMaskRequest, MaskState, SavedMask};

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
            save_missing_file(cx, world);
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
            // Only a request to close the one message window, whoever opened
            // it; the runner passes it on and the window answers in its own
            // update.
            world.close_message_request = true;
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
            split_world!(world, cx => scope);
            let (slot, path) = save_target(&scope, file);
            save_game(cx, world, slot, &path);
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

/// Command 222 on a file that does not exist: Game.exe writes the whole running game into it,
/// the changeable database included, then changes the one variable.
fn save_missing_file(cx: &Cmd<'_>, world: &mut EventWorld) {
    split_world!(world, cx => scope, saves);
    let Some((_, slot, path, var)) = write_save_args(cx.command, &scope) else {
        return;
    };
    if saves.creates_on_write(slot, &path, var) {
        save_game(cx, world, slot, &path);
    }
}

/// Saves the game into `slot` and `path` ([`save_target`]).
fn save_game(cx: &Cmd<'_>, world: &mut EventWorld, slot: i32, path: &str) {
    split_world!(
        world, cx => scope,
        saves, loaded_save, map_info, pictures, playing_bgm, playing_bgs, screen_tone, map_zoom,
        mask, character_masks, metrics,
    );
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
        random_state: Some(scope.vars.random().state()),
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
        hero_route: map_info.hero_route.clone().map(Box::new),
        // Not `map_info.hero.lift`, which adds a jump's arc to the height.
        hero_height: Some(scope.vars.hero.height),
        hero_half_tile: Some(map_info.hero.position),
        followers: map_info.followers.clone(),
        attachments: pictures.attachments().clone(),
        mask: Some(saved_mask(
            mask,
            character_masks,
            pictures,
            map_info,
            metrics,
        )),
    };
    saves.save(slot, path, &data);
}

/// The screen mask as a save keeps it: the history and the flagged pictures and characters,
/// the character requests the runner has not applied yet included.
fn saved_mask(
    mask: &MaskState,
    requests: &[CharacterMaskRequest],
    pictures: &Pictures,
    map: &MapInfo,
    metrics: &Metrics,
) -> SavedMask {
    let mut characters = map.masked_characters.clone();
    let events = saved_events(map);
    for request in requests {
        let ids = (-7..=-2).chain(events.iter().map(|event| event.id));
        request.apply_to(&mut characters, ids);
    }
    let [shown, ..] = pictures.mask_flags();
    SavedMask {
        records: mask.records(|file| metrics.get().and_then(|m| m.image_size(file))),
        pictures: shown.into_iter().collect(),
        characters,
    }
}

/// Loads the game from the slot `file` names: a missing save loads nothing, and the event goes
/// on.
fn load_game(cx: &Cmd<'_>, world: &mut EventWorld, file: i32) -> Step {
    split_world!(
        world, cx => scope,
        saves, loaded_save, pictures, playing_bgm, playing_bgs, screen_tone, map_zoom,
        audio_requests, screen_transition, transition, reserved_common_event, start_requests,
        mask, character_masks, map_info, databases_at_boot, load_copy,
    );
    let (slot, path) = save_target(&scope, file);
    let Some(mut data) = saves.load(slot, &path) else {
        return Step::Next;
    };
    if load_copy.wanted {
        load_copy.files = Some(saves.load_files(slot, &path));
    }
    // A text picture of a native save comes back as its era shows it (an engine save's text
    // is written with its literal backslashes escaped and reads back the same either way).
    for picture in data.pictures.iter_mut().flatten() {
        if let PictureSource::Text(text) = &mut picture.source {
            *text = shown_in_era(std::mem::take(text), map_info.compat);
        }
    }
    let saved_mask = data.mask.take();
    // The save's own panorama number, read before `restore_save` fills a variable the save
    // lacks from the running game: a save that holds none says nothing about the panorama.
    let panorama = data.variables.system.get(&SYSTEM_PANORAMA_NUMBER).copied();
    let signal = InterpreterSignal::GameLoaded {
        map_id: data.map_id,
        x: data.position.0,
        y: data.position.1,
        direction: data.direction,
        events: data.events.clone(),
        tiles: data.tiles.clone(),
        hero_opacity: data.hero_opacity,
        hero_move_speed: data.hero_move_speed,
        hero_route: data.hero_route.clone(),
        hero_height: data.hero_height,
        attachments: data.attachments.clone(),
        hero_half_tile: data.hero_half_tile,
        followers: data.followers.clone(),
        masked_characters: saved_mask.as_ref().map(|saved| saved.characters.clone()),
        panorama,
    };
    // Before anything reads them for the loaded game.
    if let Some(boot) = databases_at_boot {
        scope.dbs.reload_files(boot);
    }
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
    // After the pictures are the save's: its mask and their flags. A save that holds none
    // keeps the running mask.
    if let Some(saved) = saved_mask {
        mask.replay(&saved.records);
        character_masks.clear();
        pictures.restore_mask_flags([saved.pictures.into_iter().collect(), Vec::new(), Vec::new()]);
    }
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

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::picture::{PictureAction, PictureChange, PictureCommand, PictureMetrics};
    use crate::screen_mask::{MaskOp, MaskRecord};
    use crate::text_codes::ExpandedText;

    struct Square;

    impl PictureMetrics for Square {
        fn image_size(&self, _file: &str) -> Option<(u32, u32)> {
            Some((20, 20))
        }

        fn text_size(&self, _text: &ExpandedText) -> (u32, u32) {
            (0, 0)
        }
    }

    #[test]
    fn a_save_captures_the_mask_with_the_requests_not_yet_applied() {
        let mut mask = MaskState::default();
        mask.push(MaskOp::Write {
            file: "m.png".into(),
            x: 100,
            y: 50,
            center: true,
            hide: true,
        });
        let mut pictures = Pictures::default();
        for id in [1, 2] {
            pictures.apply(PictureCommand {
                ids: (id, id),
                delay: 0,
                action: PictureAction::Show {
                    source: PictureSource::File("p.png".into()),
                    change: PictureChange::default(),
                },
            });
        }
        pictures.set_mask_range(2, 2, true);
        let map = MapInfo {
            masked_characters: [-3].into(),
            ..MapInfo::default()
        };
        // The same tick's command 290: the hero on, the first follower off.
        let request = |id, on| CharacterMaskRequest {
            lo: id,
            hi: id,
            this_event: None,
            on,
        };
        let requests = [request(-2, true), request(-3, false), request(-4, true)];

        let saved = saved_mask(
            &mask,
            &requests,
            &pictures,
            &map,
            &Metrics::new(Rc::new(Square)),
        );

        assert_eq!(
            saved.records,
            vec![
                MaskRecord::Fill { hide: false },
                MaskRecord::Draw {
                    file: "m.png".into(),
                    x: 90,
                    y: 40,
                    hide: true,
                },
            ]
        );
        assert_eq!(saved.pictures, [2].into());
        assert_eq!(saved.characters, [-4, -2].into());
    }
}
