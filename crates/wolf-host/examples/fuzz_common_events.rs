// crates/wolf-host/examples/fuzz_common_events.rs
//! Common event boundary fuzzer: calls each common event of a game as the
//! function it is, alone, with the arguments the editor gives it filled with
//! extreme values, and checks that the interpreter survives: no panic
//! (division by zero, slicing a string in the middle of a character, a
//! database index out of range), no runaway loop, no call stack past the
//! limit.
//!
//! ```text
//! cargo run -p wolf-host --example fuzz_common_events -- [--target sample|v200|v3|v3735|v300_utf8|v224|...]
//!     [--data-dir DIR] [--ticks N] [--max-vectors N] [--event ID] [--all-slots]
//!     [--seed N] [--strict] [--verbose] [--json FILE]
//! ```
//!
//! An event runs in a bare interpreter, with no map: its variables are blank,
//! its databases are the game's (each event starts from the stored ones),
//! messages and key waits are confirmed and choices take the first answer. The arguments
//! are the numbers `C[0..5]` and the strings `C[5..10]` the event declares
//! (`--all-slots` fills all ten). Each takes the integer boundaries
//! `i32::MIN, -1000000, -1, 0, 1, 100, 2000000, i32::MAX` or the string
//! boundaries `"", " ", "0", "-1", "\v[0]", "\c[1]", "\0", 256 x "A", "あ"`.
//! Every combination runs when there are at most `--max-vectors` of them
//! (256 unless given); past that, the vectors are the all-default one, each
//! slot alone at each boundary, each boundary on all slots, and a seeded
//! sample of the rest.
//!
//! A run fails when it panics or stacks more than 128 frames. One that never
//! ends within `--ticks` (a menu that waits for the player, a loop an extreme
//! argument makes endless) or runs past a million commands is reported as
//! unfinished and fails only under `--strict`. Exits with 1 when any run
//! failed.

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Instant;

use wolf_core::common_event::{MAX_NUMBER_ARGS, MAX_STRING_ARGS};
use wolf_core::interpreter::MAX_COMMANDS_PER_RESUME;
use wolf_core::variables::EventScope;
use wolf_core::{
    CommonEventDef, CommonEvents, ControlInput, Databases, EventInterpreter, EventWorld,
    InterpreterSignal, NO_MAP_EVENT,
};
use wolf_host::assets::load_databases;
use wolf_host::open_dir_files;
use wolf_parsers::{CommonEvent, WolfCommonEventData};

#[allow(dead_code)]
#[path = "verify_support/mod.rs"]
mod verify_support;
use verify_support::{Args, install_panic_capture, resolve_target, take_panic, write_json};

const USAGE: &str = "usage: fuzz_common_events [--target sample|v200|v3|v3735|v300_utf8|v224|...] \
                     [--data-dir DIR] [--ticks N] [--max-vectors N] [--event ID] [--all-slots] \
                     [--seed N] [--strict] [--verbose] [--json FILE]";

const INT_BOUNDARIES: [i32; 8] = [i32::MIN, -1_000_000, -1, 0, 1, 100, 2_000_000, i32::MAX];
/// Index of 0 in [`INT_BOUNDARIES`]: what a slot holds when it is not the one
/// being varied.
const INT_BASELINE: usize = 3;
const STRING_BOUNDARY_COUNT: usize = 9;

const DEFAULT_TICKS: u32 = 1200;
const DEFAULT_MAX_VECTORS: usize = 256;
const DEFAULT_SEED: u64 = 0x5EED_CE00_F022;
/// Frames a call stack may stack (the interpreter stops calls at
/// `MAX_CALL_DEPTH`, 64, long before).
const MAX_CALL_STACK: usize = 128;
/// Commands one run may execute. A menu loop never ends on its own, and the
/// bound keeps the whole sweep of a game under a few seconds.
const OPERATION_LIMIT: u64 = 10_000;

/// The string boundary `index` of [`STRING_BOUNDARY_COUNT`].
fn string_boundary(index: usize) -> String {
    match index {
        0 => String::new(),
        1 => " ".to_owned(),
        2 => "0".to_owned(),
        3 => "-1".to_owned(),
        4 => "\\v[0]".to_owned(),
        5 => "\\c[1]".to_owned(),
        6 => "\0".to_owned(),
        7 => "A".repeat(256),
        _ => "\u{3042}".to_owned(),
    }
}

/// Arguments of one run, as indices into the boundary lists: one per number
/// slot, then one per string slot.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Vector(Vec<usize>);

impl Vector {
    fn numbers(&self, slots: Slots) -> Vec<i32> {
        self.0[..slots.numbers]
            .iter()
            .map(|&index| INT_BOUNDARIES[index])
            .collect()
    }

    fn strings(&self, slots: Slots) -> Vec<String> {
        self.0[slots.numbers..]
            .iter()
            .map(|&index| string_boundary(index))
            .collect()
    }

    fn describe(&self, slots: Slots) -> String {
        let (numbers, strings) = (self.numbers(slots), self.strings(slots));
        let numbers = numbers
            .iter()
            .enumerate()
            .map(|(slot, value)| format!("C[{slot}]={value}"));
        let strings = strings.iter().enumerate().map(|(slot, text)| {
            let text = if text.len() > 12 {
                format!("{}.. ({} bytes)", &text[..8], text.len())
            } else {
                text.clone()
            };
            format!("C[{}]={text:?}", MAX_NUMBER_ARGS + slot)
        });
        numbers.chain(strings).collect::<Vec<_>>().join(" ")
    }
}

/// How many number and string slots a run fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Slots {
    numbers: usize,
    strings: usize,
}

impl Slots {
    fn of(event: &CommonEvent, all: bool) -> Self {
        if all {
            return Self {
                numbers: MAX_NUMBER_ARGS,
                strings: MAX_STRING_ARGS,
            };
        }
        Self {
            numbers: usize::from(event.arg_num_count).min(MAX_NUMBER_ARGS),
            strings: usize::from(event.arg_str_count).min(MAX_STRING_ARGS),
        }
    }

    fn total(self) -> usize {
        self.numbers + self.strings
    }

    /// How many boundaries slot `slot` takes.
    fn radix(self, slot: usize) -> usize {
        if slot < self.numbers {
            INT_BOUNDARIES.len()
        } else {
            STRING_BOUNDARY_COUNT
        }
    }

    /// The vector whose slots all hold their baseline (0 and the empty text).
    fn baseline(self) -> Vector {
        Vector(
            (0..self.total())
                .map(|slot| if slot < self.numbers { INT_BASELINE } else { 0 })
                .collect(),
        )
    }

    /// Every combination, if there are at most `cap`.
    fn product_size(self) -> Option<usize> {
        (0..self.total()).try_fold(1usize, |size, slot| size.checked_mul(self.radix(slot)))
    }
}

/// `SplitMix64`: the same seed makes the same sample.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % u64::try_from(bound.max(1)).unwrap_or(1)).unwrap_or(0)
    }
}

/// The runs of an event with `slots`: all combinations when there are at most
/// `cap`, else the baseline, each slot alone at each boundary, each boundary
/// on all slots and a seeded sample, `cap` in all.
fn vectors(slots: Slots, cap: usize, seed: u64) -> Vec<Vector> {
    let cap = cap.max(1);
    if slots.total() == 0 {
        return vec![Vector(Vec::new())];
    }
    if let Some(size) = slots.product_size().filter(|&size| size <= cap) {
        // A counter with one digit per slot.
        let mut all = Vec::with_capacity(size);
        let mut digits = vec![0; slots.total()];
        loop {
            all.push(Vector(digits.clone()));
            let mut slot = 0;
            loop {
                if slot == digits.len() {
                    return all;
                }
                digits[slot] += 1;
                if digits[slot] < slots.radix(slot) {
                    break;
                }
                digits[slot] = 0;
                slot += 1;
            }
        }
    }
    let mut seen = HashSet::new();
    let mut chosen = Vec::new();
    let mut add = |vector: Vector, chosen: &mut Vec<Vector>| {
        if chosen.len() < cap && seen.insert(vector.clone()) {
            chosen.push(vector);
        }
    };
    add(slots.baseline(), &mut chosen);
    for slot in 0..slots.total() {
        for value in 0..slots.radix(slot) {
            let mut vector = slots.baseline();
            vector.0[slot] = value;
            add(vector, &mut chosen);
        }
    }
    for value in 0..STRING_BOUNDARY_COUNT {
        add(
            Vector(
                (0..slots.total())
                    .map(|slot| value.min(slots.radix(slot) - 1))
                    .collect(),
            ),
            &mut chosen,
        );
    }
    let mut rng = Rng(seed);
    // A sample that finds nothing new for this long gives up (few vectors
    // may be left in a small product).
    let mut misses = 0;
    while chosen.len() < cap && misses < 10_000 {
        let before = chosen.len();
        let vector = Vector(
            (0..slots.total())
                .map(|slot| rng.below(slots.radix(slot)))
                .collect(),
        );
        add(vector, &mut chosen);
        misses = if chosen.len() > before { 0 } else { misses + 1 };
    }
    chosen
}

// ---------------------------------------------------------------------------
// One run
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
enum End {
    /// The event ran to its end.
    Completed,
    /// The event asked the host for something that ends the run here (the
    /// game's end or title).
    Halted,
    /// The event was still running after the tick budget.
    OutOfTicks,
    /// The event executed more commands than the operation limit.
    OperationLimit,
}

#[derive(Debug)]
struct Run {
    end: End,
    ticks: u32,
    commands: u64,
    max_depth: usize,
    /// Opcodes the interpreter skipped.
    skipped: Vec<u32>,
}

/// Gives the interpreter's world the databases of `source` while a run lasts
/// and takes them back when it ends, however it ends.
struct DatabaseLoan<'a> {
    source: &'a mut Databases,
    world: EventWorld,
}

impl<'a> DatabaseLoan<'a> {
    fn new(source: &'a mut Databases, mut world: EventWorld) -> Self {
        world.databases = std::mem::take(source);
        Self { source, world }
    }
}

impl Drop for DatabaseLoan<'_> {
    fn drop(&mut self) {
        *self.source = std::mem::take(&mut self.world.databases);
    }
}

/// Runs `event` for at most `ticks` ticks with `vector`'s arguments. `events`
/// is the game's common events (what the event calls) and `databases` its
/// databases, which the run may change.
fn run_vector(
    events: &CommonEvents,
    databases: &mut Databases,
    event: &CommonEventDef,
    slots: Slots,
    vector: &Vector,
    ticks: u32,
) -> Run {
    let world = EventWorld {
        common_events: events.clone(),
        ..EventWorld::default()
    };
    let mut loan = DatabaseLoan::new(databases, world);
    let world = &mut loan.world;
    // What a call hands the event: its defaults, then the arguments.
    let selves = world.common_selves.get_mut(event.id);
    for (slot, &value) in event.default_numbers.iter().enumerate() {
        selves.set_int(slot, value);
    }
    for (slot, value) in vector.numbers(slots).into_iter().enumerate() {
        selves.set_int(slot, value);
    }
    for (slot, text) in vector.strings(slots).iter().enumerate() {
        selves.set_string(MAX_NUMBER_ARGS + slot, text);
    }

    let mut interpreter = EventInterpreter::new();
    interpreter.start_common(
        EventScope {
            map_id: 0,
            event_id: NO_MAP_EVENT,
        },
        event,
    );
    let mut run = Run {
        end: End::OutOfTicks,
        ticks: 0,
        commands: 0,
        max_depth: 0,
        skipped: Vec::new(),
    };
    let mut input = ControlInput::NONE;
    while run.ticks < ticks {
        run.ticks += 1;
        let signal = interpreter.resume(input, world);
        run.max_depth = run.max_depth.max(interpreter.call_depth());
        let before = std::mem::replace(&mut run.commands, interpreter.executed());
        // The interpreter cuts a turn at this many commands: the event spins.
        let spun = run.commands - before >= MAX_COMMANDS_PER_RESUME as u64;
        // Messages and choices are answered with confirm; a transfer asks the
        // host to move the hero and the event goes on.
        input = match signal {
            Some(InterpreterSignal::ShowMessage(_) | InterpreterSignal::ShowChoices { .. }) => {
                ControlInput::CONFIRM
            }
            _ if interpreter.is_waiting_for_key() => ControlInput::CONFIRM,
            _ => ControlInput::NONE,
        };
        match signal {
            Some(InterpreterSignal::Completed) => {
                run.end = End::Completed;
                break;
            }
            Some(
                InterpreterSignal::ExitGame
                | InterpreterSignal::ReturnToTitle
                | InterpreterSignal::GameLoaded { .. },
            ) => {
                run.end = End::Halted;
                break;
            }
            _ => {}
        }
        if spun || run.commands > OPERATION_LIMIT {
            run.end = End::OperationLimit;
            break;
        }
    }
    run.skipped = interpreter
        .take_unsupported()
        .iter()
        .map(|command| command.opcode)
        .collect();
    run
}

// ---------------------------------------------------------------------------
// The report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
enum FailureKind {
    Panic,
    CallStackDepth,
    /// The event never ended within the tick budget, or ran past the
    /// operation limit.
    Unfinished,
}

impl FailureKind {
    /// Whether a run of this kind fails the tool; `strict` counts the
    /// unfinished ones.
    fn fails(self, strict: bool) -> bool {
        self != Self::Unfinished || strict
    }
}

#[derive(Debug, serde::Serialize)]
struct Failure {
    kind: FailureKind,
    arguments: String,
    detail: String,
}

#[derive(Debug, Default, serde::Serialize)]
struct EventResult {
    event_id: u32,
    name: String,
    number_slots: usize,
    string_slots: usize,
    vectors: usize,
    completed: usize,
    halted: usize,
    max_call_depth: usize,
    commands: u64,
    /// Opcodes the interpreter skipped in some run.
    skipped_opcodes: Vec<u32>,
    /// The runs that failed or did not finish, with their arguments.
    failures: Vec<Failure>,
}

impl EventResult {
    fn failed(&self, strict: bool) -> bool {
        self.failures
            .iter()
            .any(|failure| failure.kind.fails(strict))
    }

    fn unfinished(&self) -> usize {
        self.failures
            .iter()
            .filter(|failure| failure.kind == FailureKind::Unfinished)
            .count()
    }
}

#[derive(Debug, Default, serde::Serialize)]
struct FuzzReport {
    target_name: String,
    events: usize,
    vectors: usize,
    commands: u64,
    failed_events: usize,
    /// Runs that never ended within the budget (they fail under `--strict`).
    unfinished_runs: usize,
    duration_ms: u64,
    results: Vec<EventResult>,
}

struct Options {
    ticks: u32,
    max_vectors: usize,
    event: Option<u32>,
    all_slots: bool,
    seed: u64,
    verbose: bool,
    strict: bool,
}

/// Runs every vector of `event` from the game's stored databases.
fn fuzz_event(
    events: &CommonEvents,
    pristine: &Databases,
    raw: &CommonEvent,
    def: &CommonEventDef,
    options: &Options,
) -> EventResult {
    let slots = Slots::of(raw, options.all_slots);
    let runs = vectors(slots, options.max_vectors, options.seed ^ u64::from(def.id));
    let mut databases = pristine.clone();
    let mut result = EventResult {
        event_id: def.id,
        name: def.name.clone(),
        number_slots: slots.numbers,
        string_slots: slots.strings,
        vectors: runs.len(),
        ..EventResult::default()
    };
    let mut skipped = HashSet::new();
    for vector in &runs {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            run_vector(events, &mut databases, def, slots, vector, options.ticks)
        }));
        let fail = |kind, detail: String| Failure {
            kind,
            arguments: vector.describe(slots),
            detail,
        };
        match outcome {
            Err(_) => result.failures.push(fail(FailureKind::Panic, take_panic())),
            Ok(run) => {
                result.commands += run.commands;
                result.max_call_depth = result.max_call_depth.max(run.max_depth);
                skipped.extend(run.skipped.iter().copied());
                match run.end {
                    End::Completed => result.completed += 1,
                    End::Halted => result.halted += 1,
                    End::OutOfTicks => result.failures.push(fail(
                        FailureKind::Unfinished,
                        format!("still running after {} ticks", run.ticks),
                    )),
                    End::OperationLimit => result.failures.push(fail(
                        FailureKind::Unfinished,
                        format!("{} commands ran in {} ticks", run.commands, run.ticks),
                    )),
                }
                if run.max_depth > MAX_CALL_STACK {
                    result.failures.push(fail(
                        FailureKind::CallStackDepth,
                        format!("{} frames stacked (limit {MAX_CALL_STACK})", run.max_depth),
                    ));
                }
            }
        }
    }
    result.skipped_opcodes = skipped.into_iter().collect();
    result.skipped_opcodes.sort_unstable();
    result
}

fn parse_options(args: &Args) -> Result<Options, String> {
    Ok(Options {
        ticks: args.number("--ticks", DEFAULT_TICKS)?,
        max_vectors: args.number("--max-vectors", DEFAULT_MAX_VECTORS)?,
        event: args
            .value("--event")
            .map(|id| id.parse().map_err(|_| format!("bad event ID '{id}'")))
            .transpose()?,
        all_slots: args.has("--all-slots"),
        seed: args.number("--seed", DEFAULT_SEED)?,
        verbose: args.has("--verbose"),
        strict: args.has("--strict"),
    })
}

fn print_result(result: &EventResult, options: &Options) {
    let failed = result.failed(options.strict);
    if !failed && !options.verbose {
        return;
    }
    let status = if failed {
        "FAIL"
    } else if result.failures.is_empty() {
        "ok"
    } else {
        "open"
    };
    println!(
        "CE {:>4} {status:<4} {:>5} runs ({} ended, {} halted) {:?}",
        result.event_id, result.vectors, result.completed, result.halted, result.name
    );
    // The first few of each kind: a hundred runs fail the same way.
    let mut shown: Vec<(FailureKind, &str)> = Vec::new();
    for failure in &result.failures {
        let key = (failure.kind, failure.detail.as_str());
        if shown.contains(&key) {
            continue;
        }
        shown.push(key);
        println!(
            "        [{:?}] {}\n        with {}",
            failure.kind, failure.detail, failure.arguments
        );
    }
    if !result.skipped_opcodes.is_empty() && options.verbose {
        println!(
            "        interpreter skipped opcodes {:?}",
            result.skipped_opcodes
        );
    }
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let setup = Args::parse(
        &raw,
        &[
            "--target",
            "--data-dir",
            "--json",
            "--ticks",
            "--max-vectors",
            "--event",
            "--seed",
        ],
        &["--all-slots", "--verbose", "--strict"],
        USAGE,
    )
    .and_then(|args| {
        let target = resolve_target(&args, USAGE)?;
        let options = parse_options(&args)?;
        Ok((args, target, options))
    });
    let (args, target, options) = match setup {
        Ok(setup) => setup,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };

    let started = Instant::now();
    let files = open_dir_files(&target.data_dir);
    let Some(bytes) = ["BasicData/CommonEvent.dat", "CommonEvent.dat"]
        .iter()
        .find_map(|path| files.read(path))
    else {
        eprintln!("CommonEvent.dat not found");
        return ExitCode::from(2);
    };
    let data = match WolfCommonEventData::from_bytes(&bytes) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("CommonEvent.dat: {error}");
            return ExitCode::from(2);
        }
    };
    let events = CommonEvents::new(&data.events);
    let databases = load_databases(files.as_ref());

    install_panic_capture();
    let mut report = FuzzReport {
        target_name: target.label.clone(),
        ..FuzzReport::default()
    };
    println!(
        "== fuzz_common_events: {} ({} common events) ==",
        target.label,
        data.events.len()
    );
    for raw in &data.events {
        if options.event.is_some_and(|id| id != raw.id) {
            continue;
        }
        let Some(def) = events.get(raw.id).map(Rc::clone) else {
            continue;
        };
        let result = fuzz_event(&events, &databases, raw, &def, &options);
        print_result(&result, &options);
        report.events += 1;
        report.vectors += result.vectors;
        report.commands += result.commands;
        report.failed_events += usize::from(result.failed(options.strict));
        report.unfinished_runs += result.unfinished();
        report.results.push(result);
    }
    report.duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    println!(
        "{} events fuzzed, {} runs, {} commands, {} events failed, {} runs unfinished, {} ms",
        report.events,
        report.vectors,
        report.commands,
        report.failed_events,
        report.unfinished_runs,
        report.duration_ms
    );
    if let Some(file) = args.value("--json")
        && let Err(why) = write_json(&PathBuf::from(file), &report)
    {
        eprintln!("--json: {why}");
        return ExitCode::from(2);
    }
    ExitCode::from(u8::from(report.failed_events > 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_core::common_event::{StartCondition, Trigger};
    use wolf_parsers::EventCommand;

    fn command(opcode: u32, int_args: &[i32]) -> EventCommand {
        EventCommand {
            command_type: opcode,
            int_args: int_args.to_vec(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }

    fn at(depth: u8, mut command: EventCommand) -> EventCommand {
        command.branch_depth = depth;
        command
    }

    fn event(id: u32, commands: Vec<EventCommand>) -> CommonEventDef {
        CommonEventDef {
            id,
            name: format!("event {id}"),
            commands: Rc::new(commands),
            default_numbers: [0; MAX_NUMBER_ARGS],
            return_index: None,
            trigger: Trigger::CallOnly,
            condition: StartCondition {
                variable: 0,
                comparison: None,
                value: 0,
            },
        }
    }

    fn run(def: &CommonEventDef, events: &CommonEvents, ticks: u32) -> Run {
        let slots = Slots {
            numbers: 2,
            strings: 0,
        };
        let vector = Vector(vec![0, 7]);
        run_vector(
            events,
            &mut Databases::default(),
            def,
            slots,
            &vector,
            ticks,
        )
    }

    #[test]
    fn small_products_run_in_full_and_large_ones_are_sampled() {
        let slots = |numbers, strings| Slots { numbers, strings };
        assert_eq!(vectors(slots(0, 0), 256, 1), vec![Vector(Vec::new())]);
        assert_eq!(vectors(slots(1, 0), 256, 1).len(), 8);
        assert_eq!(vectors(slots(2, 0), 256, 1).len(), 64);
        assert_eq!(vectors(slots(1, 1), 256, 1).len(), 72);
        // Every combination is there once.
        let all = vectors(slots(2, 0), 256, 1);
        assert_eq!(all.iter().collect::<HashSet<_>>().len(), 64);
        // Ten slots are 8^5 x 9^5 combinations: the cap holds.
        let sampled = vectors(slots(5, 5), 100, 7);
        assert_eq!(sampled.len(), 100);
        assert_eq!(sampled.iter().collect::<HashSet<_>>().len(), 100);
        // The baseline and every boundary of every slot are in.
        let big = vectors(slots(5, 5), 256, 7);
        assert_eq!(big[0], slots(5, 5).baseline());
        for slot in 0..10 {
            for value in 0..slots(5, 5).radix(slot) {
                assert!(
                    big.iter().any(|vector| vector.0[slot] == value),
                    "slot {slot} never takes boundary {value}"
                );
            }
        }
        // The same seed, the same sample.
        assert_eq!(vectors(slots(5, 5), 100, 7), sampled);
        assert_ne!(vectors(slots(5, 5), 100, 8), sampled);
    }

    #[test]
    fn vectors_name_their_boundaries() {
        let slots = Slots {
            numbers: 1,
            strings: 1,
        };
        let vector = Vector(vec![0, 7]);
        assert_eq!(vector.numbers(slots), [i32::MIN]);
        assert_eq!(vector.strings(slots), ["A".repeat(256)]);
        assert!(
            vector
                .describe(slots)
                .starts_with("C[0]=-2147483648 C[5]=\"AAAAAAAA.. (256")
        );
        assert_eq!(string_boundary(8), "あ");
    }

    #[test]
    fn extreme_arithmetic_saturates_instead_of_failing() {
        // C[0] / C[1] % C[1] into V1, with C[1] = 0, then C[0] * C[0].
        let divide = command(121, &[2_000_001, 1_600_000, 1_600_001, 0x3400]);
        let multiply = command(121, &[2_000_002, 1_600_000, 1_600_000, 0x2200]);
        let def = event(1, vec![divide, multiply]);
        let events = CommonEvents::new(&[]);
        for first in [0, 1, 7] {
            let slots = Slots {
                numbers: 2,
                strings: 0,
            };
            let run = run_vector(
                &events,
                &mut Databases::default(),
                &def,
                slots,
                &Vector(vec![first, 3]),
                10,
            );
            assert_eq!(run.end, End::Completed);
        }
    }

    #[test]
    fn a_loop_that_never_waits_hits_the_operation_limit() {
        let def = event(1, vec![command(170, &[]), at(0, command(498, &[]))]);
        let run = run(&def, &CommonEvents::new(&[]), DEFAULT_TICKS);
        assert_eq!(run.end, End::OperationLimit);
        assert!(run.ticks < 50, "{} ticks", run.ticks);
    }

    #[test]
    fn an_event_that_waits_forever_runs_out_of_ticks() {
        let def = event(
            1,
            vec![
                command(170, &[]),
                at(1, command(180, &[1])),
                at(0, command(498, &[])),
            ],
        );
        let run = run(&def, &CommonEvents::new(&[]), 30);
        assert_eq!((run.end, run.ticks), (End::OutOfTicks, 30));
    }

    #[test]
    fn recursion_stops_at_the_interpreters_call_limit() {
        // CE 5 calls itself.
        let def = event(5, vec![command(210, &[500_005, 0])]);
        let mut raw = def.clone();
        raw.id = 5;
        let events = {
            // `CommonEvents::new` takes parsed events: one with the same
            // command list.
            let parsed = CommonEvent {
                id: 5,
                condition_flags: 0,
                condition_variable: 0,
                condition_value: 0,
                arg_num_count: 0,
                arg_str_count: 0,
                name: wolf_parsers::WolfString::new("recurse"),
                commands: raw.commands.as_ref().clone(),
                description: wolf_parsers::WolfString::default(),
                memo: wolf_parsers::WolfString::default(),
                arg_names: Vec::new(),
                spec_modes: Vec::new(),
                manual_option_strings: Vec::new(),
                manual_option_values: Vec::new(),
                arg_num_default_values: Vec::new(),
                color: 0,
                cself_names: Vec::new(),
                return_var_name: wolf_parsers::WolfString::default(),
                return_value: None,
            };
            CommonEvents::new(&[parsed])
        };
        let run = run(&def, &events, 100);
        assert_eq!(run.end, End::Completed);
        assert!(run.max_depth <= MAX_CALL_STACK, "{}", run.max_depth);
    }

    #[test]
    fn options_read_their_values() {
        let parse = |args: &[&str]| {
            let raw: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            Args::parse(
                &raw,
                &["--ticks", "--max-vectors", "--event", "--seed"],
                &["--all-slots", "--verbose", "--strict"],
                USAGE,
            )
            .and_then(|args| parse_options(&args))
        };
        let defaults = parse(&[]).unwrap();
        assert_eq!(
            (defaults.ticks, defaults.max_vectors, defaults.event),
            (DEFAULT_TICKS, DEFAULT_MAX_VECTORS, None)
        );
        let given = parse(&["--event", "12", "--max-vectors", "9", "--all-slots"]).unwrap();
        assert_eq!(
            (given.event, given.max_vectors, given.all_slots),
            (Some(12), 9, true)
        );
        assert!(parse(&["--event", "x"]).is_err());
    }
}
