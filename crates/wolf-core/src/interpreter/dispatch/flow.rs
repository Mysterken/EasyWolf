//! Flow control: the wait (180), calls (210, 300) and the abort, the jumps to labels, the loops,
//! the ends of branch bodies, the commands that do nothing, and the unsupported ones.

use super::*;

/// A flow-control command's step.
pub(super) fn step_flow_control(
    cx: &mut Cmd<'_>,
    event: &mut RunningEvent,
    world: &mut EventWorld,
) -> Step {
    let command = cx.command;
    if command.command_type == OPCODE_PRO_SKIP_MARKER {
        return pro_skip_marker(cx, event, world);
    }
    let supported = match command.command_type {
        OPCODE_WAIT => {
            split_world!(world, cx => scope);
            let ticks = command
                .int_args
                .first()
                .map_or(0, |&raw| scope.get_int(raw));
            // A wait sets its count (never below 0) and the turn goes on; the check before the
            // next command counts it down by the frame step and ends the turn, so `Wait N`
            // holds the event for `N` turns and `Wait 0` for none.
            event.wait = u32::try_from(ticks).unwrap_or(0);
            return Step::Ran(true);
        }
        OPCODE_CALL | OPCODE_CALL_BY_NAME => call(cx, event, world),
        OPCODE_PRO_SYSTEM if command.int_args.first() == Some(&PRO_SYSTEM_RESTART) => {
            split_world!(world, cx => scope);
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            let arguments = expand_values(raw, |name, arg| scope.value(name, arg));
            return Step::Ended(InterpreterSignal::RestartGame { arguments });
        }
        OPCODE_BLANK
        | OPCODE_COMMENT
        | OPCODE_LEGACY_COMMENT
        | OPCODE_DEBUG_TEXT
        | OPCODE_CLEAR_DEBUG_TEXT
        | OPCODE_BRANCH_END
        | OPCODE_LABEL
        | OPCODE_CHECKPOINT
        | OPCODE_AUDIO_LEGACY_DIALOG
        | OPCODE_PRO_INIT
        | OPCODE_PRO_SYSTEM
        | OPCODE_PRO_SKIP_MARKER
        | OPCODE_PLATFORM_EXT => true,
        // A code below the first dispatched one has no case: it is skipped, its arguments unread.
        code if code < OPCODE_FIRST_DISPATCHED => true,
        _ => jump(cx, event, world),
    };
    Step::Ran(supported)
}

/// The Pro skip marker (1002) sets `GamePro.exe`'s main-abort flag while the Main Event
/// interpreter has a common event in its call stack; the Main Event tick then unwinds every
/// frame, so a skip-recovery autorun common event starts at once. The Main Event's own marker
/// ends its call stack here; a parallel interpreter's marker (a parallel common event) only
/// raises the flag and goes on. With no common event to unwind it does nothing.
fn pro_skip_marker(cx: &Cmd<'_>, event: &RunningEvent, world: &mut EventWorld) -> Step {
    if cx.parallel {
        world.abort_main_event |= world.main_event_in_common;
    } else if event
        .frames
        .iter()
        .any(|frame| frame.common_event.is_some())
    {
        return Step::Ended(InterpreterSignal::Completed);
    }
    Step::Ran(true)
}

/// The calls: past the call stack's depth or to a name no common event has, nothing (understood,
/// not unsupported); a map event's page or a common event, a new frame.
fn call(cx: &Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> bool {
    let command = cx.command;
    split_world!(world, cx => scope, common_events, map_info);
    if cx.depth >= MAX_CALL_DEPTH {
        // Past the call stack's depth no frame is pushed; the
        // command is understood, not an unsupported one.
        return true;
    }
    if command.command_type == OPCODE_CALL_BY_NAME {
        if !named_event_exists(command, &scope, common_events) {
            // a name that matches no common event is
            // passed over without an error.
            return true;
        }
    } else if let Some(page) = map_event_call(
        command,
        &scope,
        map_info,
        Some(event.scope.event_id).filter(|&id| id != NO_MAP_EVENT),
    ) {
        // A page of a map event: its commands run as a subroutine
        // in the caller's scope. An event or page the map does
        // not have is passed over without an error.
        // Its `This Event` is the callee, and so is that of any
        // common event it calls, until the frame returns.
        if let Some((callee, page_index, commands)) = page {
            let source = FrameSource::MapEvent {
                map_id: map_info.map_id,
                event_id: callee,
                page_index,
            };
            let mut called = Frame::new(commands, source);
            called.outer_event_id = Some(event.scope.event_id);
            event.scope.event_id = callee;
            event.frames.push(called);
        }
        return true;
    }
    let call = call_frame(command, &scope, cx.common_event, common_events);
    let found = call.is_some();
    let entry_map = map_info.current_scope(event.scope).map_id;
    event.frames.extend(call.map(|call| {
        let mut frame = call.enter(scope.common_selves, scope.vars);
        frame.entry_map = Some(entry_map);
        frame
    }));
    found
}

/// The abort, the jumps to labels, the loops and the ends of branch bodies; `false` for a command
/// no step knows.
fn jump(cx: &Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> bool {
    let (command, at) = (cx.command, cx.at);
    split_world!(world, cx => scope);
    let Some(frame) = event.frames.last_mut() else {
        return false;
    };
    match command.command_type {
        OPCODE_ABORT => frame.pc = cx.commands.len(),
        OPCODE_JUMP_TO_LABEL => run_jump(frame, at, command, &scope),
        OPCODE_LOOP => open_loop(frame, at, None),
        OPCODE_LOOP_COUNT => {
            let count = command
                .int_args
                .first()
                .map_or(0, |&raw| scope.get_int(raw));
            open_loop(frame, at, Some(count));
        }
        OPCODE_LOOP_BREAK => {
            if let Some(open) = frame.loops.pop() {
                frame.pc = open.end.saturating_add(1);
            }
        }
        OPCODE_LOOP_END => close_loop(frame, at),
        OPCODE_LOOP_CONTINUE => continue_loop(frame, at),
        OPCODE_CASE | OPCODE_CASE_402 | OPCODE_ELSE | OPCODE_CANCEL => {
            // The end of the case body that ran: skip the others.
            frame.pc = jump_to_case(cx.commands, at, None);
        }
        _ => return false,
    }
    true
}

/// The loop continue at `at`: the loops that ended before it are left, and the innermost open one
/// goes on (leaving past its end on its last pass).
fn continue_loop(frame: &mut Frame, at: usize) {
    while frame.loops.last().is_some_and(|open| open.end < at) {
        frame.loops.pop();
    }
    if let Some(end) = frame.loops.last().map(|open| open.end) {
        // Leaves past the end on the last pass.
        frame.pc = end.saturating_add(1);
        close_loop(frame, end);
    }
}
