//! The map's world and its events: transfers (130), move routes and their wait, reserved events,
//! the events' moves during the main event, erasing events, overwriting map chips, the tiles'
//! passability and the tileset.

use super::*;

/// A world or event command's step.
pub(super) fn step_world_and_events(
    cx: &mut Cmd<'_>,
    event: &mut RunningEvent,
    world: &mut EventWorld,
) -> Step {
    let command = cx.command;
    match command.command_type {
        OPCODE_TRANSFER => transfer(cx, event, world),
        OPCODE_MOVE_ROUTE => Step::Ran(move_route(cx, event, world)),
        OPCODE_WAIT_ROUTES => {
            // Game.exe sets the flag and returns 1; the next
            // command's check holds the event while a
            // route runs.
            event.all_routes_wait = true;
            Step::Ran(true)
        }
        OPCODE_ERASE_EVENT => erase_event(cx, event, world),
        _ => Step::Ran(map_and_events(cx, world)),
    }
}

/// Command 130: the hero's transfer to another place (the turn ends), or a map event's move.
fn transfer(cx: &Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> Step {
    let command = cx.command;
    split_world!(
        world,
        cx => scope,
        map_info,
        screen_transition,
        transition,
        event_transfers,
        follower_transfers
    );
    match transfer_signal(command, &scope, scope.databases(), map_info.map_id) {
        // a hero transfer runs again next frame
        // while a transition draws.
        Some(Transfer::Move(InterpreterSignal::MapTransfer {
            target: TRANSFER_TARGET_HERO,
            ..
        })) if screen_transition.is_running() => {
            if let Some(frame) = event.frames.last_mut() {
                frame.pc = cx.at;
            }
            Step::Yield(None)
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
            Step::Yield(Some(signal))
        }
        // A map event's move has no wait and no map change:
        // the runner places its actor, and the next command
        // runs at once.
        Some(Transfer::Event(request)) => {
            place_event_now(map_info, scope.vars, &request);
            event_transfers.push(request);
            Step::Ran(true)
        }
        Some(Transfer::Follower(request)) => {
            place_follower_now(map_info, &request);
            follower_transfers.push(request);
            Step::Ran(true)
        }
        Some(Transfer::Nobody) => Step::Ran(true),
        None => Step::Ran(false),
    }
}

/// Whether both half-tile coordinates are ones the runner accepts for a map event's or
/// follower's move.
fn transfer_in_range(x: i32, y: i32) -> bool {
    let range = 0..=crate::event::MAX_EVENT_TRANSFER_UNITS;
    range.contains(&x) && range.contains(&y)
}

/// Game.exe writes a follower's new place at once: the map information (and so command 124)
/// shows it on the next command, before the runner applies the queued request.
fn place_follower_now(map_info: &mut MapInfo, request: &FollowerTransferRequest) {
    if transfer_in_range(request.x, request.y) {
        let at = HalfPoint {
            x: request.x,
            y: request.y,
        };
        map_info.place_follower(request.follower, at);
    }
}

/// Game.exe writes a map event's new place at once: the map information and the event's
/// character variables show it on the next command, before the runner applies the queued
/// request.
fn place_event_now(
    map_info: &mut MapInfo,
    variables: &mut VariableStore,
    request: &EventTransferRequest,
) {
    if !transfer_in_range(request.x, request.y) {
        return;
    }
    let at = HalfPoint {
        x: request.x,
        y: request.y,
    };
    if !map_info.place_event(request.event_id, at) {
        return;
    }
    if let Some(fields) = variables.event_fields.get_mut(&request.event_id) {
        fields.tile = (at.x.div_euclid(2), at.y.div_euclid(2));
        fields.position = (at.x, at.y);
        fields.drawn_position = (at.x, at.y);
    }
}

/// A move route: queued for its target, the event held at the next command's check when it
/// waits, and the call yielding to the route when the interpreter yields to routes.
fn move_route(cx: &mut Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(world, cx => scope, move_routes);
    let (Some(route), Some(&raw)) = (&command.route, command.int_args.first()) else {
        return false;
    };
    if let Some(target) = route_target(scope.get_int(raw), event.scope) {
        if route.flags & ROUTE_WAIT != 0 {
            event.route_wait = Some(target);
        }
        move_routes.push(MoveRoute {
            target,
            route: route.clone(),
            common_event: cx.common_event,
        });
        *cx.route_yielded = cx.yield_routes;
    }
    // Game.exe returns 1: the event goes on, held at
    // the next command's check by a wait.
    true
}

/// Erasing an event: another one (the turn ends), this one (its list ends), or none (the command
/// runs again next frame).
fn erase_event(cx: &mut Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> Step {
    split_world!(world, cx => scope, erase_requests);
    let erase = erase_command(cx.command, &scope, cx.event_scope);
    let Some(frame) = event.frames.last_mut() else {
        return Step::Next;
    };
    match erase {
        Some(EraseTarget::Other(request)) => {
            erase_requests.extend(request);
            // Game.exe moves past the command; the turn ends.
            Step::Yield(None)
        }
        Some(EraseTarget::This(request)) => {
            erase_requests.push(request);
            // The end marker, as command 172 runs it.
            frame.pc = cx.commands.len();
            Step::Ran(true)
        }
        Some(EraseTarget::NoEvent) => {
            // No map event to erase: Game.exe leaves the command
            // to run again next frame (and shows an error when a
            // common event runs it).
            frame.pc = cx.at;
            cx.report();
            Step::Yield(None)
        }
        None => Step::Ran(false),
    }
}

/// The reserved events, the events' moves during the main event, the map chips, the tiles'
/// passability and the tileset.
fn map_and_events(cx: &Cmd<'_>, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(
        world, cx => scope,
        common_events, start_requests, reserved_common_event, events_move_during_main, map_info,
        map_chip_overwrites, tile_passability, tileset_request,
    );
    match command.command_type {
        OPCODE_RESERVE_EVENT => {
            let Some(&raw) = command.int_args.first() else {
                return false;
            };
            let target = scope.get_int(raw);
            let count = common_events.len();
            match event_target(target, cx.common_event, count) {
                EventTarget::MapEvent(id) => start_requests.push(id),
                EventTarget::CommonEvent(id) => *reserved_common_event = Some(id),
                EventTarget::None => {}
            }
            // Game.exe returns 1 on every path.
            true
        }
        OPCODE_EVENTS_MOVE_ON | OPCODE_EVENTS_MOVE_OFF => {
            // Game.exe returns 1: the event goes on.
            *events_move_during_main = command.command_type == OPCODE_EVENTS_MOVE_ON;
            true
        }
        OPCODE_OVERWRITE_MAP_CHIPS => {
            // Applied to the snapshot at once: the commands that follow
            // in this tick read the new tiles; the host's map follows
            // at the end of the tick.
            if let Some(overwrite) =
                overwrite_command(command, &scope, map_info.compat.extended_autotile_slots)
            {
                Arc::make_mut(&mut map_info.grid).apply_overwrite(&overwrite);
                map_chip_overwrites.push(overwrite);
            }
            command.int_args.len() >= OVERWRITE_ARGS
        }
        OPCODE_CHANGE_TILE_PASSABILITY => {
            // The flags are read raw; the target resolves a variable
            // reference. A command short of its arguments does nothing.
            if let [raw_target, raw_flags, ..] = command.int_args.as_slice() {
                tile_passability.change(*raw_target, scope.get_int(*raw_target), *raw_flags);
            }
            true
        }
        OPCODE_CHANGE_TILESET => {
            let tileset = command.int_args.first().map(|&raw| scope.get_int(raw));
            *tileset_request = tileset.and_then(|id| u32::try_from(id).ok());
            tileset_request.is_some()
        }
        _ => false,
    }
}
