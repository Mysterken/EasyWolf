//! The structured VM telemetry (`wolf_vm`, `wolf_var`, `wolf_xfer`): one
//! logger for the whole process, so this lives in its own test binary.

use std::sync::Mutex;

use wolf_core::variables::EventScope;
use wolf_core::{ControlInput, EventInterpreter, EventWorld};
use wolf_parsers::EventCommand;

struct Capture(Mutex<Vec<(String, String)>>);

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        if let Ok(mut lines) = self.0.lock() {
            lines.push((record.target().to_owned(), record.args().to_string()));
        }
    }

    fn flush(&self) {}
}

static CAPTURE: Capture = Capture(Mutex::new(Vec::new()));

fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
    EventCommand {
        command_type: opcode,
        int_args: int_args.to_vec(),
        branch_depth: 0,
        str_args: Vec::new(),
        route: None,
    }
}

#[test]
fn opcodes_variables_and_transfers_are_logged_under_their_targets() {
    log::set_logger(&CAPTURE).expect("one logger per process");
    log::set_max_level(log::LevelFilter::Trace);

    let scope = EventScope {
        map_id: 1,
        event_id: 7,
    };
    let mut world = EventWorld::default();
    let mut interpreter = EventInterpreter::new();
    // V[3] += 5, then command 130 transfers the hero.
    interpreter.start(
        scope,
        &[
            command(121, &[2_000_003, 5, 0, 0x100]),
            command(130, &[-1, 2, 4, 6, 0, 0, 0]),
        ],
    );
    interpreter.resume(&ControlInput::NONE, &mut world);

    let lines = CAPTURE.0.lock().expect("log lock").clone();
    let of = |target: &str| -> Vec<&str> {
        lines
            .iter()
            .filter(|(t, _)| t == target)
            .map(|(_, line)| line.as_str())
            .collect()
    };
    let vm = of("wolf_vm");
    assert!(
        vm.iter()
            .any(|l| l.contains("op=121") && l.contains("evt=7")),
        "{vm:?}"
    );
    assert!(vm.iter().any(|l| l.contains("op=130")), "{vm:?}");
    let var = of("wolf_var");
    assert!(var.iter().any(|l| l.ends_with("= 0 -> 5")), "{var:?}");
    let xfer = of("wolf_xfer");
    assert!(
        xfer.iter()
            .any(|l| l.starts_with("Map transfer: target -1 Map 0 -> Map ")),
        "{xfer:?}"
    );
}
