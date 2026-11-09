//! `crash_context`: the trail is process-wide, so this file holds one test and runs in a process
//! of its own; in a shared process the interpreter tests would overwrite it.

use wolf_core::crash_context::{active_map, last_position, record, set_active_map};

#[test]
fn the_last_command_started_is_what_is_read_back() {
    assert_eq!(last_position(), None, "nothing has run yet");
    assert_eq!(active_map(), None, "no map has been entered yet");
    set_active_map(9);
    assert_eq!(active_map(), Some(9));

    record(12, 34, None, 5, 101, 1);
    let map_event = last_position().expect("a command was recorded");
    assert_eq!(
        (map_event.map_id, map_event.event_id, map_event.common_event),
        (12, 34, None)
    );
    assert_eq!(
        (map_event.line, map_event.opcode, map_event.depth),
        (5, 101, 1)
    );
    assert_eq!(map_event.commands_run, 1);

    record(12, 34, Some(7), 0, 122, 2);
    let common = last_position().expect("a command was recorded");
    assert_eq!(common.common_event, Some(7));
    assert_eq!((common.line, common.opcode, common.depth), (0, 122, 2));
    assert_eq!(common.commands_run, 2);

    // A line that does not fit a `u32` saturates instead of wrapping.
    record(1, 1, None, usize::MAX, 0, usize::MAX);
    let saturated = last_position().expect("a command was recorded");
    if usize::BITS > 32 {
        assert_eq!((saturated.line, saturated.depth), (u32::MAX, u32::MAX));
    }
}
