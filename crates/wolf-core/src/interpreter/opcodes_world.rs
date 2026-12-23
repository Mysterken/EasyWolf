//! World commands: transfers, erase and route targets, party, and save and load.

use super::*;

/// The character command 201's resolved first argument names:
/// `-2` the hero, `-1` the map event running (none when a
/// triggered common event runs), `n >= 0` map event `n`. `-3..=-7` name
/// followers 0..=4; lower values name nothing.
pub(super) fn route_target(id: i32, running: EventScope) -> Option<RouteTarget> {
    match id {
        -2 => Some(RouteTarget::Hero),
        -1 => (running.event_id != NO_MAP_EVENT).then_some(RouteTarget::Event(running.event_id)),
        -7..=-3 => usize::try_from((-3_i32).saturating_sub(id))
            .ok()
            .map(RouteTarget::Follower),
        _ => u32::try_from(id).ok().map(RouteTarget::Event),
    }
}
/// What a command 173 erases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EraseTarget {
    /// The map event running the command.
    This(EraseRequest),
    /// The map event the target names, if it is one (`None`: a negative
    /// ID, which names none).
    Other(Option<EraseRequest>),
    /// The running event itself, when no map event runs it.
    NoEvent,
}
/// Command 173 "Erase Event": `[target,
/// frames]`. A literal target of -1 or below is the running event
/// (the interpreter's own event); any other target is resolved as a
/// reference and names a map event of the current map. `frames` is
/// resolved too, a negative count reading as 0.
pub(super) fn erase_command(
    command: &EventCommand,
    scope: &Scope<'_>,
    running: EventScope,
) -> Option<EraseTarget> {
    let &raw = command.int_args.first()?;
    let frames = command
        .int_args
        .get(1)
        .map_or(0, |&frames| scope.get_int(frames).max(0));
    if raw <= -1 {
        return Some(if running.event_id == NO_MAP_EVENT {
            EraseTarget::NoEvent
        } else {
            EraseTarget::This(EraseRequest {
                event_id: running.event_id,
                frames,
                map_id: Some(running.map_id),
            })
        });
    }
    let request = u32::try_from(scope.get_int(raw))
        .ok()
        .map(|event_id| EraseRequest {
            event_id,
            frames,
            map_id: None,
        });
    Some(EraseTarget::Other(request))
}
/// Command 221: `[dest, file, var, flags]`. `file`
/// naming a string is the save file's name (slot 0); otherwise its value is
/// the slot of `Save/SaveData<nn>.sav`. `var` is the variable read, or with
/// flags bit 0 the variable holding it. A string `dest` takes a string
/// variable, any other a number ([`Saves`]: a missing file reads as 0 or
/// `""`; system variable 24 reads 1 from a save that loads). The
/// read leaves the running game's own variable 24 alone: Game.exe reads
/// into its per-file save cache. Not modelled:
/// Game.exe's refusal of files outside the game folder (an
/// error message and no store).
pub(super) fn read_save_command(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    saves: &Saves,
) -> bool {
    let [dest, file, var, ..] = command.int_args[..] else {
        return false;
    };
    let indirect = command
        .int_args
        .get(3)
        .is_some_and(|flags| flags & READ_SAVE_INDIRECT != 0);
    let var = if indirect { scope.get_int(var) } else { var };
    let (slot, path) = save_target(scope, file);
    if scope.get_string(dest).is_some() {
        scope.set_string(dest, &saves.string(slot, &path, var))
    } else {
        scope.set_int(dest, saves.int(slot, &path, var))
    }
}
/// The save file of a 220 / 221 / 222 `file` argument: a string names the
/// file (slot 0), cleaned ([`save_path`]); otherwise its value is the slot
/// of `Save/SaveData<nn>.sav`.
pub(super) fn save_target(scope: &Scope<'_>, file: i32) -> (i32, String) {
    match scope.get_string(file) {
        Some(path) => (0, save_path(path)),
        None => (scope.get_int(file), DEFAULT_SAVE_PATH.to_owned()),
    }
}
/// The value argument, save file and variable of command 222.
pub(super) fn write_save_args(
    command: &EventCommand,
    scope: &Scope<'_>,
) -> Option<(i32, i32, String, i32)> {
    let [value, file, var, ..] = command.int_args[..] else {
        return None;
    };
    let indirect = command
        .int_args
        .get(3)
        .is_some_and(|flags| flags & READ_SAVE_INDIRECT != 0);
    let var = if indirect { scope.get_int(var) } else { var };
    let (slot, path) = save_target(scope, file);
    Some((value, slot, path, var))
}
/// Command 222: `[value, file, var, flags]`,
/// as 221 with the value written instead of read: a string `value` writes
/// its text into string variable `var`, any other its number
/// ([`Saves::set_int`]: never a self variable; a file that does not exist
/// holds the running game by now). Not modelled, as for 221: Game.exe's refusal of files
/// outside the game folder.
pub(super) fn write_save_command(command: &EventCommand, scope: &Scope<'_>, saves: &Saves) -> bool {
    let Some((value, slot, path, var)) = write_save_args(command, scope) else {
        return false;
    };
    match scope.get_string(value) {
        Some(text) => saves.set_string(slot, &path, var, &text),
        None => saves.set_int(slot, &path, var, scope.get_int(value)),
    };
    true
}
/// Frames the music of a loaded game fades over. The original runtime restarts the saved BGM and
/// BGS one frame after the load with a 20-frame fade, the length of the load's own screen
/// transition.
const LOAD_MUSIC_FADE: i32 = 20;

/// The music a loaded save plays: its BGM list row, else its file at the
/// levels the save held (100 % for an engine save), else none.
pub(super) fn load_music(data: &SaveData, dbs: &Databases) -> BgmChange {
    let play = |file: String, volume, pitch, pan| BgmChange::Play {
        file,
        volume,
        pitch,
        fade: LOAD_MUSIC_FADE,
        start: 0,
        loop_start: 0,
        pan,
    };
    match data
        .bgm_number
        .and_then(|n| list_entry(dbs, BGM_LIST_TYPE, n))
    {
        Some((file, volume, pitch)) => play(file, volume, pitch, 0),
        None if !data.bgm_file.is_empty() => {
            let levels = data.bgm_levels.unwrap_or(BgmLevels {
                volume: 100,
                pitch: 100,
                pan: 0,
            });
            // A pitch of 0 or less plays at 100 %; the Sample and v3 saves hold 0
            // there while their music plays.
            play(
                data.bgm_file.clone(),
                levels.volume,
                bgm_pitch_percent(levels.pitch),
                levels.pan,
            )
        }
        None => BgmChange::Stop {
            fade: LOAD_MUSIC_FADE,
        },
    }
}
/// The background sounds a loaded save plays: every channel playing stops, then each channel the
/// save held plays again, all with the load's music fade.
pub(super) fn load_bgs(data: &SaveData) -> Vec<AudioRequest> {
    let stop = AudioRequest::Bgs {
        channel: -1,
        change: BgmChange::Stop {
            fade: LOAD_MUSIC_FADE,
        },
    };
    std::iter::once(stop)
        .chain(data.bgs.iter().map(|(&channel, bgs)| AudioRequest::Bgs {
            channel,
            change: BgmChange::Play {
                file: bgs.file.clone(),
                volume: bgs.volume,
                pitch: bgs.pitch,
                fade: LOAD_MUSIC_FADE,
                start: 0,
                loop_start: 0,
                pan: bgs.pan,
            },
        }))
        .collect()
}
/// Puts a loaded save's state into the world: its variables (the
/// read-only system variables the host sets are kept), every common
/// event's self variables, the party, and, from a Game.exe save, the
/// changeable database and the pictures. System variable 24 reads 1, as
/// Game.exe's loader marks the state it read before copying
/// it into the running game, and system variable 25 is the `slot` loaded
/// (a boot common event loads slot 1 until it reads 1 there).
///
/// The save's database replaces the engine's values when its types and
/// fields are the engine's ([`Databases::restore_variable`]); one that
/// disagrees leaves the engine's untouched. The user and system databases
/// are not saved. The save's pictures are the whole table, so the ones
/// shown before the load go, whether or not the save holds any.
#[allow(clippy::too_many_arguments)]
pub(super) fn restore_save(
    data: SaveData,
    slot: i32,
    vars: &mut VariableStore,
    common_selves: &mut CommonSelves,
    party: &mut Party,
    databases: &mut Databases,
    pictures: &mut Pictures,
    screen_tone: &mut ScreenTone,
    map_zoom: &mut MapZoom,
) {
    if let Some(cdb) = &data.cdb
        && let Err(mismatch) = databases.restore_variable(cdb)
    {
        log::warn!("save slot {slot}: the changeable database was not restored: {mismatch:?}");
    }
    // A save without a picture table (a tail that does not decode) still
    // drops the pictures shown before the load, the title's and the menu's.
    pictures.replace(data.pictures.iter().flatten().cloned());
    // A save without a tone (an engine save, a layout not decoded) keeps the
    // one showing.
    if let Some(tone) = data.screen_tone {
        *screen_tone = tone;
    }
    // Likewise a save without a zoom keeps the one showing.
    if let Some(zoom) = data.map_zoom {
        *map_zoom = zoom;
    }
    let mut loaded = data.variables;
    // Game.exe reads the stream into the running game's objects, so a system variable the save
    // does not hold keeps the value the game has (CE 37's base font size, set once at
    // start-up). The save's own values go over the running ones, then the read-only ones are
    // the host's again.
    let running = std::mem::take(&mut vars.system);
    let mut system = running.clone();
    system.extend(loaded.system.iter().map(|(n, &value)| (n, value)));
    for (n, &value) in running.iter() {
        if is_read_only_system(n) {
            system.insert(n, value);
        }
    }
    loaded.system = system;
    // The hero shows what system variable 36 now says: the save's, or the running game's
    // when the save holds none.
    loaded.sync_hero_shadow_from_system();
    // The save holds none: what a write of -1 resolves to stays the host's.
    loaded.window_position_defaults = vars.window_position_defaults;
    loaded.system.insert(SYSTEM_SAVE_READ_CHECK, 1);
    loaded.system.insert(SYSTEM_CURRENT_SAVE, slot);
    loaded.keep_random(vars.random());
    loaded.keep_clock_tape(vars.clock_tape());
    // Game.exe puts back the state the save holds; with none, or 0, the running
    // generator goes on.
    if let Some(state) = data.random_state.filter(|&state| state != 0) {
        loaded.random().restore_state(state);
    }
    *vars = loaded;
    *common_selves = data.common_selves;
    *party = data.party;
}
/// The map events as a Game.exe save lists them: id, position, the graphic
/// shown and the facing, in map order, erased ones too.
pub(super) fn saved_events(map: &MapInfo) -> Vec<SavedEvent> {
    map.events
        .iter()
        .zip(&map.graphics)
        .enumerate()
        .filter_map(|(i, (character, graphic))| {
            Some(SavedEvent {
                id: i32::try_from(character.event?.id).ok()?,
                position: (character.position.x, character.position.y),
                graphic: graphic.clone(),
                direction: character.direction,
                erased: false,
                live: map.looks.get(i).copied(),
                route_index: None,
                move_speed: None,
                height: map.looks.get(i).map_or(0, |look| look.height),
                tile: map.tile_graphics.get(i).copied(),
                forced_route: map.event_routes.get(i).cloned().flatten(),
            })
        })
        .collect()
}
/// The map's tiles as the state stream holds them.
pub(super) fn map_tiles(map: &MapInfo) -> Option<MapTiles> {
    let grid = &*map.grid;
    let size = |n: i32| u32::try_from(n).ok();
    let dims = (
        size(grid.size.0)?,
        size(grid.size.1)?,
        u32::try_from(grid.layers).ok()?,
    );
    if grid.tiles.is_empty() {
        // A map file that omits its grid: the tiles stay with the map file.
        return Some(MapTiles {
            size: dims,
            ids: Vec::new(),
        });
    }
    MapTiles::from_rows(dims, &grid.tiles)
}
/// A file name from a string variable, as Game.exe cleans it: the `\`
/// marker `01 02 01` and doubled backslashes become one backslash.
pub(super) fn save_path(mut path: String) -> String {
    for doubled in ["\u{1}\u{2}\u{1}", "\\\\"] {
        while path.contains(doubled) {
            path = path.replace(doubled, "\\");
        }
    }
    path
}
pub(super) fn apply_party_command(
    command: &EventCommand,
    scope: &mut Scope<'_>,
    character_changes: &mut Vec<CharacterChangeRequest>,
) -> bool {
    let args = &command.int_args;
    let Some(&header) = args.first() else {
        return false;
    };
    // The sprite of operations 1..=3: the literal, or with bit 0x100 the
    // string `int_args[2]` refers to.
    let sprite = |scope: &Scope<'_>| {
        if header & 0x100 == 0 {
            command.str_args.first().map(|s| s.as_str().to_owned())
        } else {
            args.get(2).and_then(|&raw| scope.get_string(raw))
        }
    };
    match (header & 0x0F, (header >> 4) & 0x0F) {
        // Remove (the v2 game).
        (0, _) => args.get(1).is_some_and(|&position| {
            let position = scope.get_int(position);
            scope.party.remove(position)
        }),
        (1, _) => {
            let Some(&position) = args.get(1) else {
                return false;
            };
            let position = scope.get_int(position);
            sprite(scope).is_some_and(|file| scope.party.insert(position, &file))
        }
        // Replace the sprite at a position.
        (2, _) => {
            let Some(&position) = args.get(1) else {
                return false;
            };
            let position = scope.get_int(position);
            sprite(scope).is_some_and(|file| scope.party.set(position, &file))
        }
        // Remove the members with a sprite.
        (3, _) => sprite(scope).is_some_and(|file| {
            scope.party.remove_matching(&file);
            true
        }),
        // Synchro on / off: the followers step with the
        // hero. Following on / off: they trail it or stay.
        (4, op @ (3 | 4 | 9 | 10)) => {
            character_changes.push(CharacterChangeRequest {
                target: RouteTarget::Hero,
                change: match op {
                    3 | 4 => CharacterChange::PartySynchro(op == 3),
                    _ => CharacterChange::PartyFollowing(op == 9),
                },
            });
            true
        }
        // Make the party transparent / opaque: the hero's opacity, which the followers are drawn with.
        (4, op @ (5 | 6)) => {
            character_changes.push(CharacterChangeRequest {
                target: RouteTarget::Hero,
                change: CharacterChange::Opacity(if op == 5 { 0 } else { u8::MAX }),
            });
            true
        }
        // Save / load the party's graphics.
        (4, 7) => {
            scope.party.save();
            true
        }
        (4, 8) => {
            scope.party.load();
            true
        }
        (4, 1) => {
            scope.party.erase_all();
            true
        }
        (4, 0) => {
            scope.party.push_to_front();
            true
        }
        // Warp the followers onto the hero (CE 39).
        (4, 2) => {
            character_changes.push(CharacterChangeRequest {
                target: RouteTarget::Hero,
                change: CharacterChange::WarpFollowers,
            });
            true
        }
        _ => false,
    }
}
/// Command 121 flag: the operation covers a range of variables.
pub(super) const VARIABLE_RANGE_FLAG: i32 = 0x0001_0000;
/// A decoded command 130.
pub(super) enum Transfer {
    /// Someone moves: the host carries it out.
    Move(InterpreterSignal),
    /// A map event moves on the current map, with no wait.
    Event(EventTransferRequest),
    /// A party follower moves on the current map, with no wait.
    Follower(FollowerTransferRequest),
    /// The target names no one: nothing happens and the event goes on.
    Nobody,
}
/// Command 130's transition: mode `(int_args[4] >> 4)
/// & 15` 1 copies the screen and fades it out over the new map, 2 fades
/// out to the cleared screen first, holding the events
/// ([`ScreenTransition::start_map_transfer`] `wait`); 0 and the others
/// change maps at once.
pub(super) fn transfer_transition(command: &EventCommand) -> Option<bool> {
    match (command.int_args.get(4)? >> 4) & 0x0F {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Command 130's arguments: target, x, y, map ID, flags. Checked on the
/// Sample Game's hero transfers, each of which lands next to the destination
/// map's way back (for example `[-1, 12, 24, 2, 16]` into `SampleMapB`, whose
/// "Transfer to A" sits at (11, 26)). `int_args[5]`, when present, is the
/// facing (resolved, kept when it is not 1..=9 or is 5).
///
/// Game.exe's handler:
/// - target `-1` is the hero; `-10001` the hero, to the row `int_args[1]`
///   (resolved) of `SysDataBase` type 7, whose fields 0, 1 and 2 are the
///   map ID, x and y, each resolved as a reference, the coordinates in
///   tiles; `-2` the running map event; any other
///   value is resolved: `-2` then is the hero on the current map, `-3..=-7`
///   a party follower of the current map (a request for the runner; the map
///   argument is ignored, sprite or not), at
///   or below `-1000` no one (the command does nothing), and from 0 up a
///   map event ID (a request for the runner; the map argument is ignored);
/// - x, y and the map ID are resolved; a map ID of `-1` is the current map;
/// - x and y are doubled into half tiles unless flags bit 0 says they are
///   half tiles already (`2 - (flags & 1)`).
///
/// `None` for a missing argument, map or position-list cell, which skips
/// the command.
pub(super) fn transfer_signal(
    command: &EventCommand,
    scope: &Scope<'_>,
    databases: &Databases,
    current_map: u32,
) -> Option<Transfer> {
    let [raw_target, raw_x, raw_y, raw_map, ..] = command.int_args[..] else {
        return None;
    };
    let flags = command.int_args.get(4).copied().unwrap_or(0);
    let direction = command
        .int_args
        .get(5)
        .and_then(|&raw| u8::try_from(scope.get_int(raw)).ok())
        .filter(|&d| (1..=9).contains(&d) && d != 5);
    let half = |raw: i32, unit: i32| scope.get_int(raw).wrapping_mul(unit);
    let unit = if flags & TRANSFER_HALF_TILES != 0 {
        1
    } else {
        2
    };
    let map = |raw: i32| match scope.get_int(raw) {
        TRANSFER_CURRENT_MAP => Some(current_map),
        id => u32::try_from(id).ok(),
    };
    // A map event moves on the map shown: the map argument is ignored.
    let event_move = |event_id: u32| {
        Some(Transfer::Event(EventTransferRequest {
            event_id,
            x: half(raw_x, unit),
            y: half(raw_y, unit),
        }))
    };
    let (target, map_id, x, y) = match raw_target {
        TRANSFER_TARGET_POSITION_LIST => {
            let row = scope.get_int(raw_x);
            let field = |field_index| {
                let address = DbAddress {
                    type_name: None,
                    type_index: POSITION_LIST_TYPE,
                    data_name: None,
                    data_index: row,
                    field_name: None,
                    field_index,
                };
                match databases.get(DbKind::System, &address)? {
                    DbCell::Int(value) => Some(scope.get_int(value)),
                    DbCell::Str(_) => None,
                }
            };
            let map_id = u32::try_from(field(0)?).ok()?;
            let (x, y) = (field(1)?.wrapping_mul(2), field(2)?.wrapping_mul(2));
            (TRANSFER_TARGET_HERO, map_id, x, y)
        }
        TRANSFER_TARGET_HERO => (
            TRANSFER_TARGET_HERO,
            map(raw_map)?,
            half(raw_x, unit),
            half(raw_y, unit),
        ),
        TRANSFER_TARGET_THIS_EVENT => {
            return match scope.event.event_id {
                NO_MAP_EVENT => Some(Transfer::Nobody),
                running => event_move(running),
            };
        }
        _ => match scope.get_int(raw_target) {
            TRANSFER_RESOLVED_HERO => (
                TRANSFER_TARGET_HERO,
                current_map,
                half(raw_x, unit),
                half(raw_y, unit),
            ),
            // The five follower structs always exist, sprite or not: they move on the current
            // map (the map argument is ignored) and the hero stays.
            target @ -7..=-3 => {
                return Some(Transfer::Follower(FollowerTransferRequest {
                    follower: usize::try_from((-3_i32).saturating_sub(target)).ok()?,
                    x: half(raw_x, unit),
                    y: half(raw_y, unit),
                }));
            }
            target if target <= TRANSFER_NO_TARGET => return Some(Transfer::Nobody),
            target => {
                return match u32::try_from(target) {
                    Ok(event_id) => event_move(event_id),
                    Err(_) => Some(Transfer::Nobody),
                };
            }
        },
    };
    Some(Transfer::Move(InterpreterSignal::MapTransfer {
        target,
        map_id,
        x,
        y,
        flags,
        direction,
    }))
}
