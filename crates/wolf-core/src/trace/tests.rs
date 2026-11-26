use super::*;
use crate::interpreter::{ControlInput, EventInterpreter, InterpreterSignal};
use crate::test_support::command;
use crate::{EventScope, EventWorld};
use pretty_assertions::assert_eq;
use wolf_parsers::{EventCommand, WolfString};

const SCOPE: EventScope = EventScope {
    map_id: 1,
    event_id: 7,
};

/// What a [`Recorder`] saw, owned so the borrows a hook is given can end with the call.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Seen {
    Command {
        event: u32,
        page: u32,
        common_event: Option<u32>,
        code: i32,
        ip: u32,
        args: Vec<i32>,
    },
    Write {
        table: &'static str,
        index: String,
        old: String,
        new: String,
    },
    Tick {
        hero: ObjectTrace,
        events: Vec<ObjectTrace>,
        wait: WaitTrace,
    },
}

#[derive(Default)]
struct Recorder(Vec<Seen>);

fn value(value: TraceValue<'_>) -> String {
    match value {
        TraceValue::Int(n) => format!("i{n}"),
        TraceValue::Text(text) => format!("s{text}"),
    }
}

impl TraceSink for Recorder {
    fn command(&mut self, command: &CommandTrace<'_>) {
        self.0.push(Seen::Command {
            event: command.event,
            page: command.page,
            common_event: command.common_event,
            code: command.code,
            ip: command.ip,
            args: command.args.to_vec(),
        });
    }

    fn var_write(&mut self, write: &VarWriteTrace<'_>) {
        self.0.push(Seen::Write {
            table: write.space.name(),
            index: write.index.to_string(),
            old: value(write.old),
            new: value(write.new),
        });
    }

    fn tick(&mut self, tick: &TickTrace<'_>) {
        self.0.push(Seen::Tick {
            hero: tick.hero,
            events: tick.events.to_vec(),
            wait: tick.wait,
        });
    }
}

/// A world reporting to the returned recorder.
fn traced_world() -> (EventWorld, Rc<RefCell<Recorder>>) {
    let recorder = Rc::new(RefCell::new(Recorder::default()));
    let world = EventWorld {
        trace: TraceHandle::new(recorder.clone()),
        ..EventWorld::default()
    };
    (world, recorder)
}

/// Runs `commands` as page `page` of map event 7 until they complete.
fn run(commands: &[EventCommand], page: usize, world: &mut EventWorld) {
    let mut interpreter = EventInterpreter::new();
    interpreter.set_trace_page(page);
    interpreter.start(SCOPE, commands);
    for _ in 0..1_000 {
        if interpreter.resume(&ControlInput::NONE, world) == Some(InterpreterSignal::Completed) {
            return;
        }
    }
    panic!("event did not finish");
}

/// Command 121 setting `dest` to the number `to`.
fn set(dest: i32, to: i32) -> EventCommand {
    command(121, &[dest, to, 0, 0x04])
}

/// Command 122 setting string `dest` to `text`.
fn set_text(dest: i32, text: &str) -> EventCommand {
    EventCommand {
        str_args: vec![WolfString::new(text)],
        ..command(122, &[dest, 0, 0])
    }
}

fn object(id: i32, x: i32) -> ObjectTrace {
    ObjectTrace {
        id,
        x,
        y: 2 * x,
        dir: 2,
        vx: 0,
        vy: -1,
        visible: true,
    }
}

/// The writes among `seen`: `(table, index, old, new)`.
fn writes(seen: &[Seen]) -> Vec<(&str, &str, &str, &str)> {
    seen.iter()
        .filter_map(|entry| match entry {
            Seen::Write {
                table,
                index,
                old,
                new,
            } => Some((*table, index.as_str(), old.as_str(), new.as_str())),
            _ => None,
        })
        .collect()
}

#[test]
fn an_off_handle_is_a_no_op() {
    let off = TraceHandle::off();
    assert!(!off.is_on());
    assert!(!TraceHandle::default().is_on());
    // None of the hooks has a sink to reach, and none builds anything or panics.
    off.command(&CommandTrace {
        event: 1,
        page: 0,
        common_event: None,
        code: 101,
        ip: 0,
        args: &[1, 2],
    });
    off.var_write(&VarWriteTrace {
        space: TraceSpace::Common,
        index: TraceIndex::Slot(0),
        old: TraceValue::Int(0),
        new: TraceValue::Int(1),
    });
    off.tick(&TickTrace {
        hero: object(-1, 0),
        events: &[],
        wait: WaitTrace::default(),
    });
    assert_eq!(format!("{off:?}"), "TraceHandle(off)");
}

#[test]
fn an_off_world_runs_commands_like_a_traced_one() {
    let commands = [set(2_000_005, 9), set_text(3_000_001, "x")];
    let mut plain = EventWorld::default();
    run(&commands, 0, &mut plain);
    let (mut traced, recorder) = traced_world();
    run(&commands, 0, &mut traced);
    assert_eq!(plain.variables.get_int(SCOPE, 2_000_005), 9);
    assert_eq!(traced.variables.get_int(SCOPE, 2_000_005), 9);
    assert_eq!(plain.variables.string(1), traced.variables.string(1));
    assert!(!recorder.borrow().0.is_empty());
}

#[test]
fn handles_compare_equal_share_the_sink_and_print_alike() {
    let recorder = Rc::new(RefCell::new(Recorder::default()));
    let on = TraceHandle::new(recorder.clone());
    assert!(on.is_on());
    assert_eq!(on, TraceHandle::off());
    assert_eq!(format!("{on:?}"), "TraceHandle(on)");
    // A clone reports to the same sink.
    let clone = on.clone();
    clone.tick(&TickTrace {
        hero: object(-1, 0),
        events: &[],
        wait: WaitTrace::default(),
    });
    on.tick(&TickTrace {
        hero: object(-1, 1),
        events: &[],
        wait: WaitTrace::default(),
    });
    assert_eq!(recorder.borrow().0.len(), 2);
}

#[test]
fn the_noop_sink_keeps_nothing() {
    let sink = Rc::new(RefCell::new(NoopTraceSink));
    let handle = TraceHandle::new(sink);
    assert!(handle.is_on());
    let mut world = EventWorld {
        trace: handle,
        ..EventWorld::default()
    };
    run(&[set(2_000_001, 4)], 0, &mut world);
    assert_eq!(world.variables.get_int(SCOPE, 2_000_001), 4);
}

#[test]
fn a_command_is_reported_before_it_runs_with_its_operands_unresolved() {
    let (mut world, recorder) = traced_world();
    // `V[1] = 5`, then `V[2] = V[1]` whose operand stays the reference 2_000_001.
    let commands = [
        set(2_000_001, 5),
        command(121, &[2_000_002, 2_000_001, 0, 0]),
    ];
    run(&commands, 3, &mut world);
    let seen = recorder.borrow().0.clone();
    let reported: Vec<_> = seen
        .iter()
        .filter_map(|entry| match entry {
            Seen::Command {
                event,
                page,
                common_event,
                code,
                ip,
                args,
            } => Some((*event, *page, *common_event, *code, *ip, args.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        reported,
        [
            (7, 3, None, 121, 0, vec![2_000_001, 5, 0, 0x04]),
            (7, 3, None, 121, 1, vec![2_000_002, 2_000_001, 0, 0]),
        ]
    );
    // A command comes before the writes it makes.
    assert!(matches!(seen.first(), Some(Seen::Command { ip: 0, .. })));
    assert!(matches!(seen.get(1), Some(Seen::Write { .. })));
}

#[test]
fn a_variable_write_names_its_table_entry_and_both_values() {
    let (mut world, recorder) = traced_world();
    let commands = [
        set(2_000_005, 9),
        set(2_000_005, 12),
        // A self variable of map event 7.
        set(1_100_003, 4),
        // A writable system variable (the font thickness).
        set(9_000_125, 6),
        set_text(3_000_002, "hi"),
        set_text(3_000_002, "yo"),
    ];
    run(&commands, 0, &mut world);
    let seen = recorder.borrow().0.clone();
    let written = writes(&seen);
    assert_eq!(written.first(), Some(&("common", "5", "i0", "i9")));
    assert_eq!(written.get(1), Some(&("common", "5", "i9", "i12")));
    assert_eq!(written.get(2), Some(&("self", "7:3", "i0", "i4")));
    let system = written.get(3).expect("the system write");
    assert_eq!((system.0, system.1, system.3), ("sys", "125", "i6"));
    assert_eq!(written.get(4), Some(&("str", "2", "s", "shi")));
    assert_eq!(written.get(5), Some(&("str", "2", "shi", "syo")));
    assert_eq!(written.len(), 6);
}

#[test]
fn a_database_cell_write_is_reported_as_type_data_field() {
    // The variable database: type 2, data 3, field 4 (`1_100_000_000 + 2 * 1e6 + 3 * 100 + 4`).
    let write = |new| VarWriteTrace {
        space: TraceSpace::VariableDb,
        index: TraceIndex::Cell {
            ty: 2,
            data: 3,
            field: 4,
        },
        old: TraceValue::Int(0),
        new,
    };
    let recorder = Rc::new(RefCell::new(Recorder::default()));
    let handle = TraceHandle::new(recorder.clone());
    handle.var_write(&write(TraceValue::Int(8)));
    handle.var_write(&VarWriteTrace {
        old: TraceValue::Text("a"),
        ..write(TraceValue::Text("b"))
    });
    assert_eq!(
        writes(&recorder.borrow().0),
        [("cdb", "2:3:4", "i0", "i8"), ("cdb", "2:3:4", "sa", "sb")]
    );
}

#[test]
fn every_space_and_index_has_its_schema_spelling() {
    for (space, name) in [
        (TraceSpace::System, "sys"),
        (TraceSpace::SelfVar, "self"),
        (TraceSpace::Common, "common"),
        (TraceSpace::CommonSelf, "cself"),
        (TraceSpace::UserDb, "udb"),
        (TraceSpace::VariableDb, "cdb"),
        (TraceSpace::SystemDb, "sdb"),
        (TraceSpace::Text, "str"),
    ] {
        assert_eq!(space.name(), name);
    }
    assert_eq!(TraceIndex::Slot(12).to_string(), "12");
    assert_eq!(TraceIndex::Owned { owner: 7, slot: 3 }.to_string(), "7:3");
    assert_eq!(
        TraceIndex::Cell {
            ty: 1,
            data: 2,
            field: 3
        }
        .to_string(),
        "1:2:3"
    );
}

#[test]
fn a_tick_carries_the_hero_the_events_and_the_wait() {
    let recorder = Rc::new(RefCell::new(Recorder::default()));
    let handle = TraceHandle::new(recorder.clone());
    let events = [object(0, 3), object(1, 5)];
    let wait = WaitTrace {
        message: true,
        key: false,
        timer: 12,
    };
    handle.tick(&TickTrace {
        hero: object(-1, 1),
        events: &events,
        wait,
    });
    assert_eq!(
        recorder.borrow().0,
        [Seen::Tick {
            hero: object(-1, 1),
            events: events.to_vec(),
            wait,
        }]
    );
    assert_eq!(
        WaitTrace::default(),
        WaitTrace {
            message: false,
            key: false,
            timer: 0,
        }
    );
}

#[test]
fn a_handle_shares_only_the_sink_it_was_cloned_from() {
    let sink: Rc<RefCell<dyn TraceSink>> = Rc::new(RefCell::new(NoopTraceSink));
    let handle = TraceHandle::new(sink.clone());
    let other = TraceHandle::new(Rc::new(RefCell::new(NoopTraceSink)));
    assert!(handle.shares(&handle.clone()));
    assert!(handle.shares(&TraceHandle::new(sink)));
    assert!(!handle.shares(&other));
    assert!(!TraceHandle::off().shares(&TraceHandle::off()));
}
