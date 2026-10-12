//! Event command interpreter: messages (101), choices (102), conditions
//! (111), variable, string and database operations (121, 122, 250), common
//! event calls (210, 300), loops (170, 179, 171, 498), waits (180), aborts
//! (172), sound requests (140) and map transfers (130).
//!
//! Branches are flat command runs, nested by `branch_depth`. A condition or
//! choice at depth `d` is followed, at depth `d`, by its case markers (`401`
//! with a case number, `420` else, `421` cancel) and a `499` end; each case's
//! body sits at depth `d + 1`. Taking a case jumps past its marker; reaching
//! the next marker at the end of a body jumps past the `499`. Loops work the
//! same way: the body at `d + 1`, a `498` end at `d`.
//!
//! A running event is a stack of frames: the map event's page, then one per
//! common event called, each with its own common self variables.
//!
//! Not implemented, and skipped: string conditions (112, no case runs), the
//! command forms not decoded below, and every other opcode.

use std::rc::Rc;

use wolf_parsers::EventCommand;

use crate::audio::{SE_LIST_TYPE, SoundEffect, list_entry, percent};
use crate::common_event::{CommonEvents, MAX_NUMBER_ARGS, MAX_STRING_ARGS};
use crate::database::{Databases, DbAddress, DbCell, DbKind};
use crate::message::display_text_with;
use crate::variables::{
    COMMON_SELF_STRINGS, CommonSelf, Comparison, EventScope, VarRef, VariableStore,
};

/// Command 101: show a message, then wait for confirm.
pub const OPCODE_MESSAGE: u32 = 101;
/// Command 102: show choices and branch on the one picked.
pub const OPCODE_CHOICES: u32 = 102;
/// Command 111: branch on variable conditions.
pub const OPCODE_CONDITION: u32 = 111;
/// Command 112: branch on string conditions (not implemented).
pub const OPCODE_STRING_CONDITION: u32 = 112;
/// Command 121: integer variable operation.
pub const OPCODE_VARIABLE: u32 = 121;
/// Command 122: string variable operation.
pub const OPCODE_STRING: u32 = 122;
/// Command 130: transfer a character to a map position.
pub const OPCODE_TRANSFER: u32 = 130;
/// Command 140: sound (only sound effects are decoded, see [`sound_effect`]).
pub const OPCODE_SOUND: u32 = 140;
/// Command 170: loop until broken.
pub const OPCODE_LOOP: u32 = 170;
/// Command 171: break the innermost loop.
pub const OPCODE_LOOP_BREAK: u32 = 171;
/// Command 172: abort the running event (a common event returns to its caller).
pub const OPCODE_ABORT: u32 = 172;
/// Command 179: loop `int_args[0]` times.
pub const OPCODE_LOOP_COUNT: u32 = 179;
/// Command 180: wait `int_args[0]` ticks.
pub const OPCODE_WAIT: u32 = 180;
/// Command 210: call a common event by ID (`500000 + id`).
pub const OPCODE_CALL: u32 = 210;
/// Command 250: database operation.
pub const OPCODE_DATABASE: u32 = 250;
/// Command 300: call a common event by the name in `str_args[0]`.
pub const OPCODE_CALL_BY_NAME: u32 = 300;
/// A case of a condition (case `n` for its `n`-th condition) or a choice
/// (case `i + 2` for choice `i`).
pub const OPCODE_CASE: u32 = 401;
/// The else case of a condition.
pub const OPCODE_ELSE: u32 = 420;
/// The cancel case of a choice.
pub const OPCODE_CANCEL: u32 = 421;
pub const OPCODE_LOOP_END: u32 = 498;
pub const OPCODE_BRANCH_END: u32 = 499;
/// Transfer target meaning the hero (the player).
pub const TRANSFER_TARGET_HERO: i32 = -1;

/// Frames a running event may stack; deeper calls are skipped.
pub const MAX_CALL_DEPTH: usize = 64;
/// Commands one [`EventInterpreter::resume`] runs before yielding to the
/// host, so a loop without waits cannot freeze a frame.
pub const MAX_COMMANDS_PER_RESUME: usize = 100_000;

/// Case number of the first choice; choice `i` is case `i + 2`.
const FIRST_CHOICE_CASE: i32 = 2;
/// Condition header bit adding an else case.
const CONDITION_ELSE_FLAG: i32 = 0x10;
/// `210 int_args[0]`: common event `id` is `500000 + id`.
const COMMON_EVENT_CALL_BASE: i32 = 500_000;
const COMMON_EVENT_CALL_SPAN: i32 = 100_000;
/// Call header bit: the last argument is the return value's destination.
const CALL_RETURN_FLAG: i32 = 0x0100_0000;

/// Buttons pressed (not held) this tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ControlInput {
    pub confirm: bool,
    pub cancel: bool,
    pub up: bool,
    pub down: bool,
}

impl ControlInput {
    pub const CONFIRM: Self = Self {
        confirm: true,
        cancel: false,
        up: false,
        down: false,
    };
}

/// Everything events read and write besides the map: variables, databases
/// and the common events they call.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventWorld {
    pub variables: VariableStore,
    pub databases: Databases,
    pub common_events: CommonEvents,
}

/// What cancel does in a choice prompt: the high nibble of `102`'s
/// `int_args[0]`. In the Sample Game, `0` comes with a `421` cancel case,
/// `1` with none (the title menu), and `3` on two-choice prompts whose second
/// choice is "Do nothing".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceCancel {
    /// Cancel runs the `421` case.
    Branch,
    /// Cancel is ignored.
    Disabled,
    /// Cancel picks choice `i` (0-based).
    AsChoice(usize),
}

impl ChoiceCancel {
    fn from_code(code: i32) -> Self {
        match code {
            0 => Self::Branch,
            1 => Self::Disabled,
            n => Self::AsChoice(usize::try_from(n - FIRST_CHOICE_CASE).unwrap_or(0)),
        }
    }
}

/// An open choice prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoicePrompt {
    /// The choices shown: those whose text is not empty once substituted.
    pub options: Vec<String>,
    /// Index into [`Self::options`].
    pub cursor: usize,
    pub cancel: ChoiceCancel,
    /// Case number of each shown option.
    cases: Vec<i32>,
    /// Index of the `102` command in the top frame.
    at: usize,
}

/// What the interpreter needs from its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterpreterSignal {
    /// A message is shown ([`EventInterpreter::message`]) until confirm.
    ShowMessage(String),
    /// A choice prompt is open ([`EventInterpreter::choices`]) until a
    /// choice is confirmed or cancel applies.
    ShowChoices {
        choices: Vec<String>,
        cancel: ChoiceCancel,
    },
    /// Command 130. The host moves `target` (`-1` the hero), then calls
    /// [`EventInterpreter::resume`] again to continue the event.
    MapTransfer {
        target: i32,
        map_id: u32,
        x: i32,
        y: i32,
        /// `int_args[4]`, not decoded (`16` and `32` in the Sample Game).
        flags: i32,
    },
    /// The event ran to its end.
    Completed,
}

/// Runs one event's command list at a time.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EventInterpreter {
    running: Option<RunningEvent>,
    /// Sound effects requested by command 140, oldest first.
    sounds: Vec<SoundEffect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RunningEvent {
    scope: EventScope,
    /// The map event's frame, then one per common event called.
    frames: Vec<Frame>,
    /// The message shown, waiting for confirm (or kept above a choice prompt).
    message: Option<String>,
    choice: Option<ChoicePrompt>,
    /// Ticks left of a command 180 wait.
    wait: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Frame {
    commands: Rc<Vec<EventCommand>>,
    /// Next command to run.
    pc: usize,
    /// Common self variables; `None` in the map event's frame.
    cself: Option<Box<CommonSelf>>,
    /// Open loops, innermost last.
    loops: Vec<OpenLoop>,
    /// `(C[index], destination)`: the value handed to the caller on return.
    returns: Option<(usize, i32)>,
    /// The common event this frame runs; `None` for the map event.
    common_event: Option<u32>,
}

impl Frame {
    fn new(commands: Rc<Vec<EventCommand>>, cself: Option<Box<CommonSelf>>) -> Self {
        Self {
            commands,
            pc: 0,
            cself,
            loops: Vec::new(),
            returns: None,
            common_event: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenLoop {
    /// Index of the `170` / `179`.
    opener: usize,
    /// Index of the `498`.
    end: usize,
    /// Passes left for a counted loop.
    remaining: Option<i32>,
}

/// Where a branch continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaseTarget {
    Case(i32),
    Else,
    Cancel,
}

/// Variable access for one frame: references resolve against the store,
/// the map event's self variables, and the frame's common self variables.
struct Scope<'a> {
    vars: &'a mut VariableStore,
    cself: Option<&'a mut CommonSelf>,
    event: EventScope,
}

impl Scope<'_> {
    fn get_int(&self, raw: i32) -> i32 {
        match VarRef::decode(raw) {
            VarRef::CommonSelf(n) => self.cself.as_ref().map_or(0, |c| c.int(n)),
            _ => self.vars.get_int(self.event, raw),
        }
    }

    fn set_int(&mut self, raw: i32, value: i32) -> bool {
        match VarRef::decode(raw) {
            VarRef::CommonSelf(n) => self.cself.as_mut().is_some_and(|c| c.set_int(n, value)),
            _ => self.vars.set_int(self.event, raw, value),
        }
    }

    /// The string `raw` refers to: a string variable or a string slot of
    /// the common self variables.
    fn get_string(&self, raw: i32) -> Option<String> {
        match VarRef::decode(raw) {
            VarRef::String(n) => Some(self.vars.string(n).to_owned()),
            VarRef::CommonSelf(n) if COMMON_SELF_STRINGS.contains(&n) => {
                Some(self.cself.as_ref()?.string(n).to_owned())
            }
            _ => None,
        }
    }

    fn set_string(&mut self, raw: i32, value: &str) -> bool {
        match VarRef::decode(raw) {
            VarRef::CommonSelf(n) => self.cself.as_mut().is_some_and(|c| c.set_string(n, value)),
            _ => self.vars.set_string(raw, value),
        }
    }

    /// `raw` as display text with `\v[n]`, `\self[n]`, `\s[n]` and
    /// `\cself[n]` substituted.
    fn text(&self, raw: &str) -> String {
        display_text_with(raw, |name, arg| {
            let n: u32 = arg.trim().parse().ok()?;
            let index = usize::try_from(n).ok()?;
            match name {
                "v" => Some(self.vars.globals.get(&n).copied().unwrap_or(0).to_string()),
                "self" => Some(self.vars.self_var(self.event, index).to_string()),
                "s" => Some(self.vars.string(n).to_owned()),
                "cself" => {
                    let cself = self.cself.as_ref();
                    Some(if COMMON_SELF_STRINGS.contains(&index) {
                        cself.map_or("", |c| c.string(index)).to_owned()
                    } else {
                        cself.map_or(0, |c| c.int(index)).to_string()
                    })
                }
                _ => None,
            }
        })
    }
}

impl EventInterpreter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// The map event being run, if any.
    pub fn event_id(&self) -> Option<u32> {
        self.running.as_ref().map(|event| event.scope.event_id)
    }

    /// The map and event being run, if any.
    pub fn scope(&self) -> Option<EventScope> {
        self.running.as_ref().map(|event| event.scope)
    }

    /// Frames stacked by the running event (1 while no common event runs).
    pub fn call_depth(&self) -> usize {
        self.running.as_ref().map_or(0, |event| event.frames.len())
    }

    /// Each frame of the running event, outermost first: the common event
    /// it runs (`None` for the map event) and its next command index.
    pub fn call_stack(&self) -> Vec<(Option<u32>, usize)> {
        self.running.as_ref().map_or_else(Vec::new, |event| {
            event
                .frames
                .iter()
                .map(|frame| (frame.common_event, frame.pc))
                .collect()
        })
    }

    /// The message on screen, if any.
    pub fn message(&self) -> Option<&str> {
        self.running.as_ref()?.message.as_deref()
    }

    /// The open choice prompt, if any.
    pub fn choices(&self) -> Option<&ChoicePrompt> {
        self.running.as_ref()?.choice.as_ref()
    }

    /// The sound effects requested since the last call, oldest first.
    pub fn take_sounds(&mut self) -> Vec<SoundEffect> {
        std::mem::take(&mut self.sounds)
    }

    /// Starts `commands` for `scope`'s event (a copy is kept, so the map may
    /// change while it runs), replacing any running event. Nothing runs until
    /// [`Self::resume`].
    pub fn start(&mut self, scope: EventScope, commands: &[EventCommand]) {
        self.running = Some(RunningEvent {
            scope,
            frames: vec![Frame::new(Rc::new(commands.to_vec()), None)],
            message: None,
            choice: None,
            wait: 0,
        });
    }

    /// Runs commands until one needs the host: a message or choice prompt
    /// (waiting for `input` on later calls), a wait, a transfer, the end of
    /// the event, or [`MAX_COMMANDS_PER_RESUME`] commands. While waiting,
    /// calls whose input does not answer return `None`, as do calls when no
    /// event is running.
    pub fn resume(
        &mut self,
        input: ControlInput,
        world: &mut EventWorld,
    ) -> Option<InterpreterSignal> {
        let event = self.running.as_mut()?;
        if event.wait > 0 {
            event.wait -= 1;
            return None;
        }
        // A message dismissed this call stays up if a choice follows it.
        let mut dismissed = None;
        if let Some(prompt) = &mut event.choice {
            let target = answer_choice(prompt, input)?;
            let at = prompt.at;
            event.choice = None;
            event.message = None;
            if let Some(frame) = event.frames.last_mut() {
                frame.pc = jump_to_case(&frame.commands, at, Some(target));
            }
        } else if event.message.is_some() {
            if !input.confirm {
                return None;
            }
            dismissed = event.message.take();
        }

        let EventWorld {
            variables,
            databases,
            common_events,
        } = world;
        for _ in 0..MAX_COMMANDS_PER_RESUME {
            let depth = event.frames.len();
            let Some(frame) = event.frames.last_mut() else {
                self.running = None;
                return Some(InterpreterSignal::Completed);
            };
            let commands = Rc::clone(&frame.commands);
            let Some(command) = commands.get(frame.pc) else {
                return_from_frame(event, variables);
                continue;
            };
            let at = frame.pc;
            frame.pc += 1;
            let carried = dismissed.take();
            let mut scope = Scope {
                vars: variables,
                cself: frame.cself.as_deref_mut(),
                event: event.scope,
            };
            match command.command_type {
                OPCODE_MESSAGE => {
                    let raw = command.str_args.first().map_or("", |s| s.as_str());
                    let text = scope.text(raw);
                    event.message = Some(text.clone());
                    return Some(InterpreterSignal::ShowMessage(text));
                }
                OPCODE_CHOICES => {
                    let Some(prompt) = choice_prompt(command, at, &scope) else {
                        frame.pc = jump_to_case(&commands, at, None);
                        continue;
                    };
                    let signal = InterpreterSignal::ShowChoices {
                        choices: prompt.options.clone(),
                        cancel: prompt.cancel,
                    };
                    event.message = carried;
                    event.choice = Some(prompt);
                    return Some(signal);
                }
                OPCODE_CONDITION => {
                    let target = evaluate_condition(command, &scope);
                    frame.pc = jump_to_case(&commands, at, target);
                }
                OPCODE_STRING_CONDITION => frame.pc = jump_to_case(&commands, at, None),
                OPCODE_VARIABLE => apply_variable_operation(command, &mut scope),
                OPCODE_STRING => apply_string_operation(command, &mut scope),
                OPCODE_DATABASE => apply_database_operation(command, &mut scope, databases),
                OPCODE_TRANSFER => {
                    if let Some(signal) = transfer_signal(command) {
                        return Some(signal);
                    }
                }
                OPCODE_SOUND => {
                    if let Some(sound) = sound_effect(command, &scope, databases) {
                        self.sounds.push(sound);
                    }
                }
                OPCODE_WAIT => {
                    let ticks = command
                        .int_args
                        .first()
                        .map_or(0, |&raw| scope.get_int(raw));
                    if let Ok(ticks @ 1..) = u32::try_from(ticks) {
                        event.wait = ticks - 1;
                        return None;
                    }
                }
                OPCODE_CALL | OPCODE_CALL_BY_NAME => {
                    if depth < MAX_CALL_DEPTH {
                        if let Some(callee) = call_frame(command, &scope, common_events) {
                            event.frames.push(callee);
                        }
                    }
                }
                OPCODE_ABORT => frame.pc = commands.len(),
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
                        frame.pc = open.end + 1;
                    }
                }
                OPCODE_LOOP_END => close_loop(frame, at),
                OPCODE_CASE | OPCODE_ELSE | OPCODE_CANCEL => {
                    // The end of the case body that ran: skip the others.
                    frame.pc = jump_to_case(&commands, at, None);
                }
                _ => {}
            }
        }
        None
    }
}

/// Pops the top frame, handing a common event's return value to its
/// caller; the event completes when no frame is left.
fn return_from_frame(event: &mut RunningEvent, vars: &mut VariableStore) {
    let Some(finished) = event.frames.pop() else {
        return;
    };
    let (Some((index, destination)), Some(cself)) = (finished.returns, finished.cself) else {
        return;
    };
    let Some(caller) = event.frames.last_mut() else {
        return;
    };
    let mut scope = Scope {
        vars,
        cself: caller.cself.as_deref_mut(),
        event: event.scope,
    };
    if COMMON_SELF_STRINGS.contains(&index) {
        scope.set_string(destination, cself.string(index));
    } else {
        scope.set_int(destination, cself.int(index));
    }
}

/// The frame for a 210 or 300 call, or `None` when the callee is unknown.
///
/// `int_args[1]` packs the call: bits 0..4 the numeric argument count `n`,
/// bits 4..8 the string argument count `s`, bit `12 + j` string argument `j`
/// given literally (in `str_args`, after the callee name for 300) rather
/// than as a reference, and bit 24 a return destination. `int_args[2..]`
/// then holds `n` numbers, `s` string references (placeholders when
/// literal) and the destination. Checked against the declared argument
/// counts of every callee in the Sample Game. Numbers resolve in the
/// caller's scope; arguments left out take the callee's defaults.
fn call_frame(command: &EventCommand, caller: &Scope<'_>, events: &CommonEvents) -> Option<Frame> {
    let args = &command.int_args;
    let (callee, literal_offset) = if command.command_type == OPCODE_CALL {
        let id = args.first()?.checked_sub(COMMON_EVENT_CALL_BASE)?;
        if !(0..COMMON_EVENT_CALL_SPAN).contains(&id) {
            return None;
        }
        (events.get(u32::try_from(id).ok()?)?, 0)
    } else {
        (events.by_name(command.str_args.first()?.as_str())?, 1)
    };
    let header = args.get(1).copied().unwrap_or(0);
    let numbers = usize::try_from(header & 0x0F).unwrap_or(0);
    let strings = usize::try_from((header >> 4) & 0x0F).unwrap_or(0);
    let values = args.get(2..).unwrap_or(&[]);

    let mut cself = CommonSelf::default();
    for slot in 0..MAX_NUMBER_ARGS {
        let value = match values.get(slot) {
            Some(&raw) if slot < numbers => caller.get_int(raw),
            _ => callee.default_numbers[slot],
        };
        cself.set_int(slot, value);
    }
    for j in 0..strings.min(MAX_STRING_ARGS) {
        let literal = header & (1 << (12 + j)) != 0;
        let text = if literal {
            command
                .str_args
                .get(literal_offset + j)
                .map(|s| s.as_str().to_owned())
        } else {
            values
                .get(numbers + j)
                .and_then(|&raw| caller.get_string(raw))
        };
        cself.set_string(COMMON_SELF_STRINGS.start + j, &text.unwrap_or_default());
    }
    let destination = (header & CALL_RETURN_FLAG != 0)
        .then(|| values.get(numbers + strings).copied())
        .flatten();
    let mut frame = Frame::new(Rc::clone(&callee.commands), Some(Box::new(cself)));
    frame.returns = callee.return_index.zip(destination);
    frame.common_event = Some(callee.id);
    Some(frame)
}

/// Opens the loop at `at`: forever (170, `count` `None`) or `count` times
/// (179). Skipped when its end is missing or the count is not positive.
fn open_loop(frame: &mut Frame, at: usize, count: Option<i32>) {
    let Some(end) = loop_end(&frame.commands, at) else {
        frame.pc = skip_block(&frame.commands, at);
        return;
    };
    if count.is_some_and(|count| count <= 0) {
        frame.pc = end + 1;
        return;
    }
    let remaining = count;
    frame.loops.push(OpenLoop {
        opener: at,
        end,
        remaining,
    });
}

/// At the `498` at `at`: back to the start of its loop for another pass,
/// else on past it.
fn close_loop(frame: &mut Frame, at: usize) {
    // Loops left by a jump are closed with the first end reached outside them.
    while frame.loops.last().is_some_and(|open| open.end < at) {
        frame.loops.pop();
    }
    let Some(open) = frame.loops.last_mut() else {
        return;
    };
    if open.end != at {
        return;
    }
    match &mut open.remaining {
        Some(remaining) if *remaining <= 1 => {
            frame.loops.pop();
        }
        Some(remaining) => {
            *remaining -= 1;
            frame.pc = open.opener + 1;
        }
        None => frame.pc = open.opener + 1,
    }
}

/// Index of the `498` closing the loop opened at `opener`: the first
/// command after it back at the opener's depth.
fn loop_end(commands: &[EventCommand], opener: usize) -> Option<usize> {
    let depth = commands.get(opener)?.branch_depth;
    let (index, command) = commands
        .iter()
        .enumerate()
        .skip(opener + 1)
        .find(|(_, c)| c.branch_depth <= depth)?;
    (command.branch_depth == depth && command.command_type == OPCODE_LOOP_END).then_some(index)
}

/// The first command after the block opened at `opener` (its body is deeper).
fn skip_block(commands: &[EventCommand], opener: usize) -> usize {
    let depth = commands.get(opener).map_or(0, |c| c.branch_depth);
    commands
        .iter()
        .enumerate()
        .skip(opener + 1)
        .find(|(_, c)| c.branch_depth <= depth)
        .map_or(commands.len(), |(index, _)| index)
}

/// The prompt for command 102: `int_args[0]` holds the choice count (low
/// nibble) and the cancel rule (high nibble); `str_args` the choice texts.
/// Choices whose text is empty once substituted are hidden ("If the string is
/// blank, it won't be displayed in the choices", Sample Game "Cook"); `None`
/// when none is left. Alignment tags (`<C>`, `<L>`, `<R>`) are dropped.
fn choice_prompt(command: &EventCommand, at: usize, scope: &Scope<'_>) -> Option<ChoicePrompt> {
    let header = command.int_args.first().copied().unwrap_or(0);
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    let (mut options, mut cases) = (Vec::new(), Vec::new());
    for (case, raw) in (FIRST_CHOICE_CASE..).zip(command.str_args.iter().take(count)) {
        let text = scope.text(raw.as_str());
        let text = ["<C>", "<L>", "<R>"]
            .iter()
            .fold(text.as_str(), |t, tag| t.strip_prefix(tag).unwrap_or(t))
            .to_owned();
        if !text.is_empty() {
            options.push(text);
            cases.push(case);
        }
    }
    (!options.is_empty()).then_some(ChoicePrompt {
        options,
        cursor: 0,
        cancel: ChoiceCancel::from_code((header >> 4) & 0x0F),
        cases,
        at,
    })
}

/// Moves the cursor (wrapping) or picks the branch to take.
fn answer_choice(prompt: &mut ChoicePrompt, input: ControlInput) -> Option<CaseTarget> {
    let count = prompt.options.len().max(1);
    if input.confirm {
        let case = prompt.cases.get(prompt.cursor).copied()?;
        return Some(CaseTarget::Case(case));
    }
    if input.cancel {
        match prompt.cancel {
            ChoiceCancel::Branch => return Some(CaseTarget::Cancel),
            ChoiceCancel::AsChoice(index) => {
                let case = FIRST_CHOICE_CASE + i32::try_from(index).unwrap_or(0);
                return Some(CaseTarget::Case(case));
            }
            ChoiceCancel::Disabled => {}
        }
    }
    if input.down {
        prompt.cursor = (prompt.cursor + 1) % count;
    }
    if input.up {
        prompt.cursor = (prompt.cursor + count - 1) % count;
    }
    None
}

/// Command 111: `int_args[0]` holds the condition count (low nibble) and the
/// else flag (`0x10`); then `(left, right, operator)` per condition, both
/// sides resolved as references. The first condition that holds picks case
/// `n` (1-based); with none, the else case if flagged.
fn evaluate_condition(command: &EventCommand, scope: &Scope<'_>) -> Option<CaseTarget> {
    let args = &command.int_args;
    let header = args.first().copied()?;
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    for (n, condition) in (1..).zip(args[1..].chunks_exact(3).take(count)) {
        let (left, right) = (scope.get_int(condition[0]), scope.get_int(condition[1]));
        if Comparison::from_code(condition[2]).is_some_and(|op| op.holds(left, right)) {
            return Some(CaseTarget::Case(n));
        }
    }
    (header & CONDITION_ELSE_FLAG != 0).then_some(CaseTarget::Else)
}

/// Where a branch opened at `opener` continues for `target`: just past the
/// matching case marker, else past the branch's `499` end.
fn jump_to_case(commands: &[EventCommand], opener: usize, target: Option<CaseTarget>) -> usize {
    let depth = commands.get(opener).map_or(0, |c| c.branch_depth);
    for (index, command) in commands.iter().enumerate().skip(opener + 1) {
        if command.branch_depth < depth {
            return index;
        }
        if command.branch_depth > depth {
            continue;
        }
        let matches = match (command.command_type, target) {
            (OPCODE_CASE, Some(CaseTarget::Case(n))) => command.int_args.first() == Some(&n),
            (OPCODE_ELSE, Some(CaseTarget::Else)) | (OPCODE_CANCEL, Some(CaseTarget::Cancel)) => {
                true
            }
            (OPCODE_CASE | OPCODE_ELSE | OPCODE_CANCEL, _) => false,
            (OPCODE_BRANCH_END, _) => return index + 1,
            // Not a marker at the branch's depth: malformed, resume here.
            _ => return index,
        };
        if matches {
            return index + 1;
        }
    }
    commands.len()
}

/// `a ? b` for operator code `op` (bits 12..16 of a 121 command): `0` +,
/// `1` -, `2` *, `3` /, `4` %. `None` for other codes and division by 0.
fn combine(op: i32, a: i32, b: i32) -> Option<i32> {
    match op {
        0 => Some(a.wrapping_add(b)),
        1 => Some(a.wrapping_sub(b)),
        2 => Some(a.wrapping_mul(b)),
        3 => (b != 0).then(|| a.wrapping_div(b)),
        4 => (b != 0).then(|| a.wrapping_rem(b)),
        _ => None,
    }
}

/// `current ?= value` for assignment code `op` (bits 8..12 of a 121
/// command, bits 4..8 of a 250 command): `0` =, `1` +=, `2` -=, `3` *=,
/// `4` /=, `5` %=, `6` at least, `7` at most, `8` absolute value. `None` for
/// other codes and division by 0.
fn assign(op: i32, current: i32, value: i32) -> Option<i32> {
    match op {
        0 => Some(value),
        1 => Some(current.wrapping_add(value)),
        2 => Some(current.wrapping_sub(value)),
        3 => Some(current.wrapping_mul(value)),
        4 => (value != 0).then(|| current.wrapping_div(value)),
        5 => (value != 0).then(|| current.wrapping_rem(value)),
        6 => Some(current.max(value)),
        7 => Some(current.min(value)),
        8 => Some(value.wrapping_abs()),
        _ => None,
    }
}

/// Command 121: `[dest, a, b, flags]`. Bits 12..16 of `flags` combine `a` and
/// `b` ([`combine`]); bits 8..12 apply the result to `dest` ([`assign`]).
/// Decoded from the comments next to the Sample Game's 4,148 variable
/// operations (for example "Add 1 and divide by 2 to get the remainder" is
/// `0x100` then `0x500`). Arithmetic wraps.
///
/// Skipped, as not decoded: any low-byte flag, a fifth argument (ranges),
/// other operators (including `6`, random), and division or remainder by 0.
fn apply_variable_operation(command: &EventCommand, scope: &mut Scope<'_>) {
    let [dest, a, b, flags] = command.int_args[..] else {
        return;
    };
    if flags & !0xFF00 != 0 {
        return;
    }
    let Some(value) = combine((flags >> 12) & 0x0F, scope.get_int(a), scope.get_int(b)) else {
        return;
    };
    if let Some(result) = assign((flags >> 8) & 0x0F, scope.get_int(dest), value) {
        scope.set_int(dest, result);
    }
}

/// Command 122 in its plain form, `[dest, 0, ..]`: string variable `dest`
/// becomes `str_args[0]` (Sample Game "Cook" sets a choice text this way;
/// "Change Items" sets the unit in `C[9]`). Other forms are skipped.
fn apply_string_operation(command: &EventCommand, scope: &mut Scope<'_>) {
    let (Some(&dest), Some(0)) = (command.int_args.first(), command.int_args.get(1).copied())
    else {
        return;
    };
    let text = command.str_args.first().map_or("", |s| s.as_str());
    scope.set_string(dest, text);
}

/// Command 250: `[type, data, field, flags, value]`, with names in
/// `str_args[1..4]`. Decoded from the Sample Game's 3,000-odd database
/// operations against the databases that hold each named type:
///
/// - bits 8..12: the database ([`DbKind`]: 0 variable, 1 system, 2 user);
/// - bits 12..16: `1` reads the cell into reference `value` (applying the
///   [`assign`] operator to it), `0` writes `value` to the cell (applying the
///   operator to the cell);
/// - bits 4..8: the [`assign`] operator ("between 0 and the maximum
///   quantity" is `6` with 0, then `7` with the maximum);
/// - bits 0..4: `0` numbers, or `2` writing the literal `str_args[0]` to a
///   string cell (`=` or `+=`);
/// - bits 16, 17, 18: type, data, field given by name (else by index; the
///   indices resolve as references).
///
/// Other forms are skipped.
fn apply_database_operation(command: &EventCommand, scope: &mut Scope<'_>, dbs: &mut Databases) {
    let args = &command.int_args;
    let (Some(&flags), Some(kind)) = (
        args.get(3),
        args.get(3)
            .and_then(|flags| DbKind::from_code((flags >> 8) & 0x0F)),
    ) else {
        return;
    };
    if flags >> 19 != 0 {
        return;
    }
    let name = |bit: i32, slot: usize| {
        (flags & (1 << (16 + bit)) != 0)
            .then(|| command.str_args.get(slot).map(|s| s.as_str()))
            .flatten()
    };
    let index = |slot: usize| args.get(slot).map_or(-1, |&raw| scope.get_int(raw));
    let address = DbAddress {
        type_name: name(0, 1),
        type_index: index(0),
        data_name: name(1, 2),
        data_index: index(1),
        field_name: name(2, 3),
        field_index: index(2),
    };
    let op = (flags >> 4) & 0x0F;
    match ((flags >> 12) & 0x0F, flags & 0x0F) {
        // Read the cell into `value`.
        (1, 0) => {
            let Some(&dest) = args.get(4) else {
                return;
            };
            match dbs.get(kind, &address) {
                Some(DbCell::Int(cell)) => {
                    if let Some(result) = assign(op, scope.get_int(dest), cell) {
                        scope.set_int(dest, result);
                    }
                }
                Some(DbCell::Str(cell)) if op == 0 => {
                    scope.set_string(dest, &cell);
                }
                _ => {}
            }
        }
        // Write `value` (a number, or a string reference) to the cell.
        (0, 0) => {
            let Some(&raw) = args.get(4) else {
                return;
            };
            let cell = match dbs.get(kind, &address) {
                Some(DbCell::Int(cell)) => assign(op, cell, scope.get_int(raw)).map(DbCell::Int),
                Some(DbCell::Str(cell)) => scope
                    .get_string(raw)
                    .and_then(|text| string_op(op, cell, &text)),
                None => None,
            };
            if let Some(cell) = cell {
                dbs.set(kind, &address, cell);
            }
        }
        // Write the literal string.
        (0, 2) => {
            let text = command.str_args.first().map_or("", |s| s.as_str());
            if let Some(DbCell::Str(cell)) = dbs.get(kind, &address) {
                if let Some(cell) = string_op(op, cell, text) {
                    dbs.set(kind, &address, cell);
                }
            }
        }
        _ => {}
    }
}

/// `=` or `+=` (append) on a string cell.
fn string_op(op: i32, current: String, text: &str) -> Option<DbCell> {
    match op {
        0 => Some(DbCell::Str(text.to_owned())),
        1 => Some(DbCell::Str(current + text)),
        _ => None,
    }
}

/// The sound effect of command 140, or `None` for its other forms.
///
/// `int_args[0]`: bits 4..8 the kind (`2` sound effect; `0` BGM and `1` BGS
/// are not decoded), bits 8..24 zero for "play" (other values come with
/// stops), bits 24..32 the source: `2` the file in `str_args[0]` with
/// `int_args[4]` volume % and `int_args[5]` pitch %, `0` or `1` row
/// `int_args[1]` of the system database's SE list with that row's volume
/// and pitch. `int_args[7]`, when present, is the pan, `-255` left to `255`
/// right (Sample Game "Panning Parrot" sweeps it from -255 in steps of 30).
/// Every argument resolves as a reference; the file name is substituted
/// (common events pass `\cself[9]`).
fn sound_effect(command: &EventCommand, scope: &Scope<'_>, dbs: &Databases) -> Option<SoundEffect> {
    let args = &command.int_args;
    let header = *args.first()?;
    if (header >> 4) & 0x0F != 2 || (header >> 8) & 0xFFFF != 0 {
        return None;
    }
    let arg = |i: usize| args.get(i).map_or(0, |&raw| scope.get_int(raw));
    let (file, volume, pitch) = match (header >> 24) & 0xFF {
        2 => {
            let raw = command.str_args.first().map_or("", |s| s.as_str());
            (scope.text(raw), arg(4), arg(5))
        }
        0 | 1 => list_entry(dbs, SE_LIST_TYPE, arg(1))?,
        _ => return None,
    };
    (!file.is_empty()).then(|| SoundEffect {
        file,
        volume: percent(volume, 2.0),
        pitch: percent(pitch, 2.0).max(0.5),
        pan: (arg(7) as f32 / 255.0).clamp(-1.0, 1.0),
    })
}

/// Command 130's arguments: target, x, y, map ID, flags. Checked on the
/// Sample Game's hero transfers, each of which lands next to the destination
/// map's way back (for example `[-1, 12, 24, 2, 16]` into `SampleMapB`, whose
/// "Transfer to A" sits at (11, 26)). Commands with fewer than 4 arguments or
/// a negative map ID are not understood and yield `None`.
fn transfer_signal(command: &EventCommand) -> Option<InterpreterSignal> {
    let [target, x, y, map_id, ..] = command.int_args[..] else {
        return None;
    };
    Some(InterpreterSignal::MapTransfer {
        target,
        map_id: u32::try_from(map_id).ok()?,
        x,
        y,
        flags: command.int_args.get(4).copied().unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{command, message, test_common_event, test_database};
    use pretty_assertions::assert_eq;
    use wolf_parsers::WolfString;

    const SCOPE: EventScope = EventScope {
        map_id: 1,
        event_id: 7,
    };
    const NONE: ControlInput = ControlInput {
        confirm: false,
        cancel: false,
        up: false,
        down: false,
    };
    const CANCEL: ControlInput = ControlInput {
        cancel: true,
        ..NONE
    };
    const DOWN: ControlInput = ControlInput { down: true, ..NONE };
    const UP: ControlInput = ControlInput { up: true, ..NONE };

    /// `command` at branch depth `depth`.
    fn at(depth: u8, mut command: EventCommand) -> EventCommand {
        command.branch_depth = depth;
        command
    }

    fn choices(header: i32, options: &[&str]) -> EventCommand {
        EventCommand {
            str_args: options.iter().map(|o| WolfString::new(*o)).collect(),
            ..command(OPCODE_CHOICES, &[header])
        }
    }

    fn shown(text: &str) -> Option<InterpreterSignal> {
        Some(InterpreterSignal::ShowMessage(text.to_owned()))
    }

    /// Starts `commands` and returns the interpreter and a fresh store.
    fn run(commands: &[EventCommand]) -> (EventInterpreter, EventWorld) {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        (interpreter, EventWorld::default())
    }

    /// Resumes until the event completes, confirming every message, and
    /// returns the messages shown.
    fn messages(interpreter: &mut EventInterpreter, vars: &mut EventWorld) -> Vec<String> {
        let mut shown = Vec::new();
        let mut input = NONE;
        for _ in 0..1_000 {
            match interpreter.resume(input, vars) {
                Some(InterpreterSignal::ShowMessage(text)) => shown.push(text),
                Some(InterpreterSignal::Completed) | None => return shown,
                Some(other) => panic!("unexpected {other:?}"),
            }
            input = ControlInput::CONFIRM;
        }
        panic!("event did not finish: {shown:?}")
    }

    /// Runs `commands` with `vars` and returns the messages shown.
    fn messages_with(commands: &[EventCommand], mut vars: EventWorld) -> Vec<String> {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        messages(&mut interpreter, &mut vars)
    }

    #[test]
    fn idle_interpreter_does_nothing() {
        let mut interpreter = EventInterpreter::new();
        let mut vars = EventWorld::default();
        assert!(!interpreter.is_running());
        assert_eq!(interpreter.resume(ControlInput::CONFIRM, &mut vars), None);
        assert_eq!(
            (interpreter.message(), interpreter.event_id()),
            (None, None)
        );
        assert!(interpreter.choices().is_none());
    }

    #[test]
    fn messages_block_until_confirm() {
        let (mut interpreter, mut vars) = run(&[message("@3\nYuichi\n  Hi!"), message("Bye")]);
        assert_eq!(
            (interpreter.is_running(), interpreter.scope()),
            (true, Some(SCOPE))
        );
        assert_eq!(interpreter.message(), None, "nothing runs before resume");
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("Yuichi\n  Hi!"));
        for input in [NONE, CANCEL, DOWN] {
            assert_eq!(interpreter.resume(input, &mut vars), None, "still waiting");
        }
        assert_eq!(interpreter.message(), Some("Yuichi\n  Hi!"));
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("Bye")
        );
        let done = interpreter.resume(ControlInput::CONFIRM, &mut vars);
        assert_eq!(done, Some(InterpreterSignal::Completed));
        assert!(!interpreter.is_running());
    }

    #[test]
    fn messages_substitute_variables() {
        // Sample Game "Edy": "...already at\nLevel \self[1]."
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_001, 12);
        vars.variables.set_int(SCOPE, 2_000_003, -5);
        vars.variables.set_string(3_000_000, "Wolfarl");
        let text = message("\\s[0] is at Level \\self[1]. V3=\\v[3], \\self[9]");
        assert_eq!(
            messages_with(&[text], vars),
            ["Wolfarl is at Level 12. V3=-5, 0"]
        );
    }

    #[test]
    fn extracts_transfer_arguments() {
        // Sample Game, SampleMapA "Dungeon Door".
        let (mut interpreter, mut vars) =
            run(&[command(130, &[-1, 7, 27, 3, 32]), message("after")]);
        assert_eq!(
            interpreter.resume(NONE, &mut vars),
            Some(InterpreterSignal::MapTransfer {
                target: TRANSFER_TARGET_HERO,
                map_id: 3,
                x: 7,
                y: 27,
                flags: 32,
            })
        );
        assert!(interpreter.is_running());
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("after"));
    }

    #[test]
    fn skips_malformed_transfers() {
        let short = command(130, &[-1, 7, 27]);
        let negative_map = command(130, &[-1, 7, 27, -1, 0]);
        let (mut interpreter, mut vars) = run(&[short, negative_map, command(130, &[-1, 1, 2, 4])]);
        assert_eq!(
            interpreter.resume(NONE, &mut vars),
            Some(InterpreterSignal::MapTransfer {
                target: -1,
                map_id: 4,
                x: 1,
                y: 2,
                flags: 0,
            })
        );
        let done = interpreter.resume(NONE, &mut vars);
        assert_eq!(done, Some(InterpreterSignal::Completed));
    }

    /// Runs one 121 command on `dest` = `initial` and returns `dest`.
    fn operate(initial: i32, a: i32, b: i32, flags: i32) -> i32 {
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_000, initial);
        vars.variables.set_int(SCOPE, 2_000_001, 6);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(121, &[1_100_000, a, b, flags])]);
        interpreter.resume(NONE, &mut vars);
        vars.variables.get_int(SCOPE, 1_100_000)
    }

    #[test]
    fn variable_operations_assign_and_update() {
        // Assignment operators (bits 8..12) with a literal operand.
        assert_eq!(operate(10, 3, 0, 0x000), 3, "=");
        assert_eq!(operate(10, 3, 0, 0x100), 13, "+=");
        assert_eq!(operate(10, 3, 0, 0x200), 7, "-=");
        assert_eq!(operate(10, 3, 0, 0x300), 30, "*=");
        assert_eq!(operate(10, 3, 0, 0x400), 3, "/=");
        assert_eq!(operate(10, 3, 0, 0x500), 1, "%=");
        assert_eq!(operate(0, 1, 0, 0x600), 1, "at least 1");
        assert_eq!(operate(5, 1, 0, 0x600), 5);
        assert_eq!(operate(5, 3, 0, 0x700), 3, "at most 3");
        assert_eq!(operate(5, -2, 0, 0x800), 2, "absolute value");
        // Operands combine first (bits 12..16), and resolve references:
        // V1 = 6.
        assert_eq!(operate(0, 2_000_001, 1, 0x1000), 5, "V1 - 1");
        assert_eq!(operate(0, -2, 2_000_001, 0x2000), -12, "-2 * V1");
        assert_eq!(operate(0, 2_000_001, 4, 0x3000), 1, "V1 / 4");
        assert_eq!(operate(0, 2_000_001, 4, 0x4000), 2, "V1 % 4");
        assert_eq!(operate(100, 2_000_001, 4, 0x3200), 99, "-= V1 / 4");
        // Sample Game "Taiga": add 1, then % 2 toggles 0 and 1.
        assert_eq!(operate(operate(0, 1, 0, 0x100), 2, 0, 0x500), 1);
        assert_eq!(operate(i32::MAX, 1, 0, 0x100), i32::MIN, "wraps");
    }

    #[test]
    fn undecoded_variable_operations_change_nothing() {
        for flags in [0x0004, 0x0010, 0x6000, 0x5000, 0x0900, 0x10000] {
            assert_eq!(operate(10, 3, 1, flags), 10, "{flags:#x}");
        }
        assert_eq!(operate(10, 0, 0, 0x400), 10, "/= 0");
        assert_eq!(operate(10, 1, 0, 0x3000), 10, "1 / 0");
        let mut vars = EventWorld::default();
        let mut interpreter = EventInterpreter::new();
        let range = command(121, &[1_100_000, 5, 0, 0x10000, 3]);
        interpreter.start(SCOPE, &[range, command(121, &[1_600_000, 5, 0, 0])]);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(vars, EventWorld::default());
    }

    #[test]
    fn string_operations_assign_literals() {
        // Sample Game "Cook (Bakery)".
        let text = |s: &str| vec![WolfString::new(s)];
        let set = EventCommand {
            str_args: text("Eat here (Learn a skill)"),
            ..command(122, &[3_000_000, 0, 0])
        };
        let (mut interpreter, mut vars) = run(&[set]);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(vars.variables.string(0), "Eat here (Learn a skill)");
        let clear = EventCommand {
            str_args: text(""),
            ..command(122, &[3_000_000, 0])
        };
        let append = EventCommand {
            str_args: text("x"),
            ..command(122, &[3_000_000, 256])
        };
        interpreter.start(SCOPE, &[clear, append]);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(vars.variables.string(0), "", "the append form is skipped");
    }

    /// Sample Game "Dungeon Door": two cases, `self0 >= 1` and `self0 == 0`.
    fn door() -> Vec<EventCommand> {
        vec![
            command(111, &[2, 1_100_000, 1, 1, 1_100_000, 0, 2]),
            command(401, &[1]),
            at(1, message("open")),
            at(1, command(0, &[])),
            command(401, &[2]),
            at(1, message("locked")),
            at(1, command(0, &[])),
            command(499, &[]),
            message("after"),
        ]
    }

    #[test]
    fn conditions_run_the_first_case_that_holds() {
        assert_eq!(
            messages_with(&door(), EventWorld::default()),
            ["locked", "after"]
        );
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_000, 3);
        assert_eq!(messages_with(&door(), vars), ["open", "after"]);
        // Neither holds: straight to the end.
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 1_100_000, -1);
        assert_eq!(messages_with(&door(), vars), ["after"]);
    }

    #[test]
    fn conditions_compare_with_each_operator() {
        // One condition on V0 against 1 per operator code, with an else case.
        let branch = |operator: i32| {
            vec![
                command(111, &[0x11, 2_000_000, 1, operator]),
                command(401, &[1]),
                at(1, message("yes")),
                command(420, &[0]),
                at(1, message("no")),
                command(499, &[]),
            ]
        };
        let cases = [
            (0, [false, false, true]),
            (1, [false, true, true]),
            (2, [false, true, false]),
        ];
        let more = [
            (3, [true, true, false]),
            (4, [true, false, false]),
            (5, [true, false, true]),
        ];
        for (operator, expected) in cases.into_iter().chain(more) {
            for (value, &holds) in [0, 1, 2].iter().zip(&expected) {
                let mut vars = EventWorld::default();
                vars.variables.set_int(SCOPE, 2_000_000, *value);
                let got = messages_with(&branch(operator), vars);
                assert_eq!(
                    got,
                    [if holds { "yes" } else { "no" }],
                    "op {operator}, V0 = {value}"
                );
            }
        }
        // Both sides resolve references: V0 > V1.
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_000, 5);
        vars.variables.set_int(SCOPE, 2_000_001, 4);
        let compare = [
            command(111, &[1, 2_000_000, 2_000_001, 0]),
            command(401, &[1]),
            at(1, message("greater")),
            command(499, &[]),
        ];
        assert_eq!(messages_with(&compare, vars), ["greater"]);
        // Unknown operators never hold.
        assert_eq!(messages_with(&branch(9), EventWorld::default()), ["no"]);
    }

    #[test]
    fn nested_branches_skip_inner_bodies() {
        // Outer V0 == 0, inner V1 == 1; only the outer case runs fully.
        let commands = [
            command(111, &[0x11, 2_000_000, 0, 2]),
            command(401, &[1]),
            at(1, command(111, &[1, 2_000_001, 1, 2])),
            at(1, command(401, &[1])),
            at(2, message("inner")),
            at(1, command(499, &[])),
            at(1, message("outer")),
            command(420, &[0]),
            at(1, message("else")),
            command(499, &[]),
            message("end"),
        ];
        assert_eq!(
            messages_with(&commands, EventWorld::default()),
            ["outer", "end"]
        );
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_001, 1);
        assert_eq!(messages_with(&commands, vars), ["inner", "outer", "end"]);
        let mut vars = EventWorld::default();
        vars.variables.set_int(SCOPE, 2_000_000, 1);
        assert_eq!(messages_with(&commands, vars), ["else", "end"]);
    }

    #[test]
    fn string_conditions_run_no_case() {
        let commands = [
            command(112, &[17, 3_000_000]),
            command(401, &[1]),
            at(1, message("string case")),
            command(420, &[0]),
            at(1, message("string else")),
            command(499, &[]),
            message("after"),
        ];
        assert_eq!(messages_with(&commands, EventWorld::default()), ["after"]);
    }

    /// Sample Game "Innkeeper": a message, then two choices; cancel acts as
    /// the second ("Do nothing", header `0x32`).
    fn innkeeper() -> Vec<EventCommand> {
        vec![
            message("Welcome!"),
            choices(0x32, &["Full recovery", "Do nothing"]),
            command(401, &[2]),
            at(1, message("A full recovery it is!")),
            command(401, &[3]),
            at(1, command(0, &[])),
            command(499, &[]),
            message("Bye"),
        ]
    }

    #[test]
    fn choices_open_under_the_message_before_them() {
        let (mut interpreter, mut vars) = run(&innkeeper());
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("Welcome!"));
        let signal = interpreter.resume(ControlInput::CONFIRM, &mut vars);
        assert_eq!(
            signal,
            Some(InterpreterSignal::ShowChoices {
                choices: vec!["Full recovery".to_owned(), "Do nothing".to_owned()],
                cancel: ChoiceCancel::AsChoice(1),
            })
        );
        assert_eq!(
            interpreter.message(),
            Some("Welcome!"),
            "kept above the choices"
        );
        assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
        assert_eq!(interpreter.resume(NONE, &mut vars), None);
        // The cursor wraps both ways.
        interpreter.resume(UP, &mut vars);
        assert_eq!(interpreter.choices().map(|p| p.cursor), Some(1));
        interpreter.resume(DOWN, &mut vars);
        assert_eq!(interpreter.choices().map(|p| p.cursor), Some(0));
        let picked = interpreter.resume(ControlInput::CONFIRM, &mut vars);
        assert_eq!(picked, shown("A full recovery it is!"));
        assert!(interpreter.choices().is_none());
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("Bye")
        );
    }

    #[test]
    fn cancel_follows_the_prompt_rule() {
        // 0x32: cancel = the second choice.
        let (mut interpreter, mut vars) = run(&innkeeper());
        interpreter.resume(NONE, &mut vars);
        interpreter.resume(ControlInput::CONFIRM, &mut vars);
        assert_eq!(interpreter.resume(CANCEL, &mut vars), shown("Bye"));

        // 0x02: cancel runs the 421 case (Sample Game "Yuichi").
        let branch = [
            choices(0x02, &["Give Tasty Bread", "Some other time"]),
            command(401, &[2]),
            at(1, message("Yaaay!")),
            command(401, &[3]),
            command(421, &[0]),
            at(1, message("cancelled")),
            command(499, &[]),
        ];
        let (mut interpreter, mut vars) = run(&branch);
        assert!(matches!(
            interpreter.resume(NONE, &mut vars),
            Some(InterpreterSignal::ShowChoices {
                cancel: ChoiceCancel::Branch,
                ..
            })
        ));
        assert_eq!(interpreter.resume(CANCEL, &mut vars), shown("cancelled"));

        // 0x13: cancel is ignored (Sample Game title menu).
        let menu = [
            choices(0x13, &["<C>Start", "<C>Continue", "<C>Quit"]),
            command(499, &[]),
        ];
        let (mut interpreter, mut vars) = run(&menu);
        interpreter.resume(NONE, &mut vars);
        let options = interpreter.choices().map(|p| p.options.clone());
        assert_eq!(
            options,
            Some(vec!["Start".into(), "Continue".into(), "Quit".into()])
        );
        assert_eq!(interpreter.resume(CANCEL, &mut vars), None);
        assert!(interpreter.choices().is_some());
    }

    #[test]
    fn blank_choices_are_hidden() {
        // Sample Game "Cook (Bakery)": choice 0 is "\s[0]", blank once learned.
        let prompt = [
            choices(0x02, &["\\s[0]", "I'll have it to go"]),
            command(401, &[2]),
            at(1, message("eat here")),
            command(401, &[3]),
            at(1, message("to go")),
            command(421, &[0]),
            command(499, &[]),
        ];
        let (mut interpreter, mut vars) = run(&prompt);
        interpreter.resume(NONE, &mut vars);
        let options = interpreter.choices().map(|p| p.options.clone());
        assert_eq!(options, Some(vec!["I'll have it to go".to_owned()]));
        // The one shown keeps its own case.
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("to go")
        );

        let mut vars = EventWorld::default();
        vars.variables.set_string(3_000_000, "Eat here");
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &prompt);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(interpreter.choices().map(|p| p.options.len()), Some(2));
        assert_eq!(
            interpreter.resume(ControlInput::CONFIRM, &mut vars),
            shown("eat here")
        );

        // All blank: the prompt is skipped.
        let empty = [
            choices(0x01, &[""]),
            command(401, &[2]),
            at(1, message("x")),
            command(499, &[]),
        ];
        assert_eq!(
            messages_with(&empty, EventWorld::default()),
            Vec::<String>::new()
        );
    }

    #[test]
    fn start_replaces_the_running_event() {
        let (mut interpreter, mut vars) = run(&[message("one")]);
        interpreter.resume(NONE, &mut vars);
        let other = EventScope {
            event_id: 2,
            ..SCOPE
        };
        interpreter.start(other, &[message("two")]);
        assert_eq!(
            (interpreter.event_id(), interpreter.message()),
            (Some(2), None)
        );
        assert_eq!(interpreter.resume(NONE, &mut vars), shown("two"));
    }

    // ---- loops -------------------------------------------------------------

    /// `V[n] += by`.
    fn add(n: i32, by: i32) -> EventCommand {
        command(121, &[2_000_000 + n, by, 0, 0x100])
    }

    fn v(world: &EventWorld, n: i32) -> i32 {
        world.variables.get_int(SCOPE, 2_000_000 + n)
    }

    /// Runs `commands` without input until they complete; returns the world.
    fn run_to_end(commands: &[EventCommand], mut world: EventWorld) -> EventWorld {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        for _ in 0..1_000 {
            if interpreter.resume(NONE, &mut world) == Some(InterpreterSignal::Completed) {
                return world;
            }
        }
        panic!("event did not finish");
    }

    #[test]
    fn counted_loops_repeat_their_body() {
        // Sample Game "Change Members" loops 179 over the party size.
        let commands = [
            command(179, &[3]),
            at(1, add(0, 1)),
            command(498, &[]),
            add(1, 1),
        ];
        let world = run_to_end(&commands, EventWorld::default());
        assert_eq!((v(&world, 0), v(&world, 1)), (3, 1));
        // The count resolves as a reference; 0 or less skips the body.
        let mut world = EventWorld::default();
        world.variables.set_int(SCOPE, 2_000_005, 4);
        let by_variable = [
            command(179, &[2_000_005]),
            at(1, add(0, 1)),
            command(498, &[]),
        ];
        assert_eq!(v(&run_to_end(&by_variable, world), 0), 4);
        for count in [0, -2] {
            let skipped = [
                command(179, &[count]),
                at(1, add(0, 1)),
                command(498, &[]),
                add(1, 1),
            ];
            let world = run_to_end(&skipped, EventWorld::default());
            assert_eq!((v(&world, 0), v(&world, 1)), (0, 1), "count {count}");
        }
    }

    #[test]
    fn breaks_leave_the_innermost_loop() {
        // 170 forever: V0 += 1; if V0 >= 3, break (171 from inside a branch).
        let forever = [
            command(170, &[]),
            at(1, add(0, 1)),
            at(1, command(111, &[1, 2_000_000, 3, 1])),
            at(1, command(401, &[1])),
            at(2, command(171, &[])),
            at(1, command(499, &[])),
            command(498, &[]),
            add(1, 1),
        ];
        let world = run_to_end(&forever, EventWorld::default());
        assert_eq!((v(&world, 0), v(&world, 1)), (3, 1));
        // Nested: the inner loop breaks after one pass of 2, the outer runs 3.
        let nested = [
            command(179, &[3]),
            at(1, command(179, &[2])),
            at(2, add(0, 1)),
            at(2, command(171, &[])),
            at(1, command(498, &[])),
            at(1, add(1, 1)),
            command(498, &[]),
        ];
        let world = run_to_end(&nested, EventWorld::default());
        assert_eq!((v(&world, 0), v(&world, 1)), (3, 3));
    }

    #[test]
    fn endless_loops_yield_to_the_host() {
        let spin = [command(170, &[]), at(1, add(0, 1)), command(498, &[])];
        let (mut interpreter, mut world) = run(&spin);
        assert_eq!(interpreter.resume(NONE, &mut world), None);
        assert!(interpreter.is_running());
        // 100,000 commands per resume: the body's add and the loop end.
        let after_one = v(&world, 0);
        assert_eq!(
            after_one,
            i32::try_from(MAX_COMMANDS_PER_RESUME / 2).unwrap()
        );
        interpreter.resume(NONE, &mut world);
        assert_eq!(v(&world, 0), 2 * after_one);
    }

    #[test]
    fn waits_pause_for_ticks() {
        let (mut interpreter, mut world) = run(&[command(180, &[3]), message("done")]);
        for tick in 0..3 {
            assert_eq!(interpreter.resume(NONE, &mut world), None, "tick {tick}");
        }
        assert_eq!(interpreter.resume(NONE, &mut world), shown("done"));
        // A wait of 0 does not pause.
        let (mut interpreter, mut world) = run(&[command(180, &[0]), message("now")]);
        assert_eq!(interpreter.resume(NONE, &mut world), shown("now"));
    }

    #[test]
    fn sounds_are_decoded_and_queued_for_the_host() {
        let sound = |args: &[i32], file: &str| EventCommand {
            str_args: vec![WolfString::new(file)],
            ..command(140, args)
        };
        let commands = [
            // Sample Game "Yuichi": a file at 100 % / 100 %.
            sound(&[0x0200_0020, 0, 0, 0, 100, 100], "SE/System_Get2_wolf.ogg"),
            // "Explosion sound": 60 % volume, 70 % pitch.
            sound(
                &[0x0200_0020, 0, 0, 0, 60, 70, 0],
                "SE/Effect_Bomb1_panop.ogg",
            ),
            // "Panning Parrot": SE list row 1 (50 % / 120 %), pan from Self 0.
            sound(&[0x20, 1, 0, 0, 0, 0, 0, 1_100_000], ""),
            // An empty file name, a BGM command and a stop are not sounds.
            sound(&[0x0200_0020, 0, 0, 0, 100, 100], ""),
            sound(&[0x0200_0000, 10, 0, 0, 100, 100, 0], "BGM/x.mid"),
            sound(&[0x00ff_ff00, 10, 0, 0], ""),
            // An SE list row that does not exist.
            sound(&[0x20, 9, 0, 0, 0, 0, 0, 0], ""),
        ];
        let (mut interpreter, mut world) = run(&commands);
        world.databases.system = Some(crate::test_support::test_system_database());
        world.variables.set_int(SCOPE, 1_100_000, -255);
        interpreter.resume(NONE, &mut world);
        let effect = |file: &str, volume, pitch, pan| SoundEffect {
            file: file.to_owned(),
            volume,
            pitch,
            pan,
        };
        assert_eq!(
            interpreter.take_sounds(),
            [
                effect("SE/System_Get2_wolf.ogg", 1.0, 1.0, 0.0),
                effect("SE/Effect_Bomb1_panop.ogg", 0.6, 0.7, 0.0),
                effect("SystemFile/SE_Cursor.ogg", 0.5, 1.2, -1.0),
            ]
        );
        assert!(interpreter.take_sounds().is_empty());
    }

    #[test]
    fn sound_files_are_substituted_and_clamped() {
        // A common event playing its string argument (C[5]) as the file, as
        // the Sample Game passes `\cself[9]`.
        let play = EventCommand {
            str_args: vec![WolfString::new("\\cself[5]")],
            ..command(140, &[0x0200_0020, 0, 0, 0, 300, 20, 0, 999])
        };
        let mut caller = command(300, &[0, 0x1010, 0]);
        caller.str_args = vec![WolfString::new("Play"), WolfString::new("SE/Hit.ogg")];
        let events = vec![test_common_event(1, "Play", 0, 1, None, vec![play])];
        let (mut interpreter, mut world) = run(&[caller]);
        world.common_events = crate::common_event::CommonEvents::new(&events);
        interpreter.resume(NONE, &mut world);
        let sounds = interpreter.take_sounds();
        assert_eq!(sounds.len(), 1);
        assert_eq!(sounds[0].file, "SE/Hit.ogg");
        // 300 % volume caps at 2.0, 20 % pitch at 0.5, pan 999 at 1.0.
        assert_eq!(
            (sounds[0].volume, sounds[0].pitch, sounds[0].pan),
            (2.0, 0.5, 1.0)
        );
    }

    // ---- common events -----------------------------------------------------

    fn world_with(events: Vec<wolf_parsers::CommonEvent>) -> EventWorld {
        EventWorld {
            common_events: crate::common_event::CommonEvents::new(&events),
            ..EventWorld::default()
        }
    }

    #[test]
    fn calls_pass_arguments_and_return_values() {
        // CE 17: C[10] = C[0] * 2, returned. Called like the Sample Game's
        // "Yuichi": 210 [500017, 0x01000001, 17, 1100001].
        let double = command(121, &[1_600_010, 1_600_000, 2, 0x2000]);
        let events = vec![test_common_event(
            17,
            "Double",
            1,
            0,
            Some(10),
            vec![double],
        )];
        let call = command(210, &[500_017, 0x0100_0001, 17, 1_100_001]);
        let world = run_to_end(&[call], world_with(events));
        assert_eq!(world.variables.self_var(SCOPE, 1), 34);
    }

    #[test]
    fn calls_resolve_arguments_in_the_callers_scope() {
        // Outer (CE 1) calls Inner (CE 2) by name with its own C[0] + 1,
        // and returns what Inner returns.
        let inner = test_common_event(
            2,
            "Inner",
            1,
            0,
            Some(10),
            vec![command(121, &[1_600_010, 1_600_000, 100, 0])],
        );
        let mut by_name = command(300, &[0, 0x0100_0001, 1_600_001, 1_600_011]);
        by_name.str_args = vec![WolfString::new("Inner")];
        let outer = test_common_event(
            1,
            "Outer",
            1,
            0,
            Some(11),
            vec![command(121, &[1_600_001, 1_600_000, 1, 0]), by_name],
        );
        let call = command(210, &[500_001, 0x0100_0001, 5, 2_000_000]);
        let world = run_to_end(&[call], world_with(vec![inner, outer]));
        assert_eq!(v(&world, 0), 106);
    }

    #[test]
    fn calls_take_string_arguments_and_defaults() {
        // "Say": message "\cself[5] x\cself[0] (\cself[1])"; C[1] defaults to 1.
        let say = test_common_event(
            3,
            "Say",
            2,
            1,
            None,
            vec![message("\\cself[5] x\\cself[0] (\\cself[1])")],
        );
        // One number (7), one literal string (bit 12) after the name.
        let mut literal = command(300, &[0, 0x1011, 7, 0]);
        literal.str_args = vec![WolfString::new("Say"), WolfString::new("Herb")];
        // One number, one string by reference (S[0]).
        let by_reference = command(210, &[500_003, 0x0011, 2, 3_000_000]);
        let mut world = world_with(vec![say]);
        world.variables.set_string(3_000_000, "Bread");
        assert_eq!(
            messages_with(&[literal, by_reference], world),
            ["Herb x7 (1)", "Bread x2 (1)"]
        );
    }

    #[test]
    fn aborts_return_to_the_caller() {
        // Sample Game "Get Item Quantity": an invalid ID shows an error and
        // aborts (172); the caller goes on.
        let checker = test_common_event(
            4,
            "Check",
            1,
            0,
            Some(10),
            vec![
                command(121, &[1_600_010, 9, 0, 0]),
                command(172, &[]),
                command(121, &[1_600_010, 99, 0, 0]),
            ],
        );
        let commands = [
            command(210, &[500_004, 0x0100_0001, 0, 2_000_000]),
            add(1, 1),
        ];
        let world = run_to_end(&commands, world_with(vec![checker]));
        assert_eq!((v(&world, 0), v(&world, 1)), (9, 1), "returned C[10] = 9");
        // At the top level, 172 ends the event.
        let world = run_to_end(&[command(172, &[]), add(1, 1)], EventWorld::default());
        assert_eq!(v(&world, 1), 0);
    }

    #[test]
    fn unknown_calls_are_skipped() {
        let mut by_name = command(300, &[0, 0]);
        by_name.str_args = vec![WolfString::new("Nobody")];
        let commands = [
            command(210, &[500_099, 0]),
            command(210, &[600_100, 3, 1, 2, 3]),
            command(210, &[17, 0]),
            by_name,
            add(0, 1),
        ];
        assert_eq!(v(&run_to_end(&commands, EventWorld::default()), 0), 1);
    }

    #[test]
    fn recursion_stops_at_the_call_depth_limit() {
        // CE 5 adds 1 to V0 and calls itself.
        let recurse = test_common_event(
            5,
            "Recurse",
            0,
            0,
            None,
            vec![add(0, 1), command(210, &[500_005, 0])],
        );
        let (mut interpreter, mut world) = run(&[command(210, &[500_005, 0])]);
        world.common_events = crate::common_event::CommonEvents::new(&[recurse]);
        let mut depth = 0;
        let mut done = None;
        for _ in 0..10 {
            depth = depth.max(interpreter.call_depth());
            done = interpreter.resume(NONE, &mut world);
            if done.is_some() {
                break;
            }
        }
        assert_eq!(done, Some(InterpreterSignal::Completed));
        // The map frame plus 63 common event frames.
        assert_eq!(v(&world, 0), i32::try_from(MAX_CALL_DEPTH - 1).unwrap());
    }

    // ---- databases ---------------------------------------------------------

    fn db_world() -> EventWorld {
        EventWorld {
            databases: crate::database::Databases {
                variable: Some(test_database()),
                user: Some(test_database()),
                system: None,
            },
            ..EventWorld::default()
        }
    }

    /// Command 250 on "Owned Items" (type and field by name) row `data`.
    fn owned(data: i32, flags: i32, value: i32) -> EventCommand {
        EventCommand {
            str_args: ["", "Owned Items", "", "Owned Quantity"]
                .map(WolfString::new)
                .to_vec(),
            ..command(250, &[4, data, 0, 0x50000 | flags, value])
        }
    }

    fn quantity(world: &EventWorld, data: i32) -> Option<crate::database::DbCell> {
        let address = crate::database::DbAddress {
            type_name: Some("Owned Items"),
            type_index: 0,
            data_name: None,
            data_index: data,
            field_name: None,
            field_index: 0,
        };
        world
            .databases
            .get(crate::database::DbKind::Variable, &address)
    }

    #[test]
    fn database_operations_write_and_read_cells() {
        use crate::database::DbCell::Int;
        // Sample Game "Change Items": += amount, at least 0, at most max;
        // then read back (bit 12) into V0.
        let commands = [
            owned(17, 0x10, 5),
            owned(17, 0x60, 0),
            owned(17, 0x70, 3),
            owned(17, 0x1000, 2_000_000),
            owned(1, 0x1010, 2_000_000),
        ];
        let world = run_to_end(&commands, db_world());
        assert_eq!(quantity(&world, 17), Some(Int(3)));
        assert_eq!(v(&world, 0), 6, "3 read, then += row 1's 3");
        // Data indices resolve as references.
        let mut world = db_world();
        world.variables.set_int(SCOPE, 2_000_009, 1);
        let world = run_to_end(&[owned(2_000_009, 0x20, 1)], world);
        assert_eq!(quantity(&world, 1), Some(Int(2)));
    }

    #[test]
    fn database_operations_handle_strings_and_names() {
        // Sample Game "Change Items" reads the user database's item name
        // into C[8]; here into S[0], with the data row given by name too.
        let mut name = command(250, &[2, 1, 0, 0x51200, 3_000_000]);
        name.str_args = ["", "Items", "", "Item Name"].map(WolfString::new).to_vec();
        let mut world = run_to_end(&[name.clone()], db_world());
        assert_eq!(world.variables.string(0), "Herb");
        // Literal string writes to the user database (low nibble 2): = then
        // += append.
        let mut write = command(250, &[1, 0, 0, 0x50202]);
        write.str_args = ["Bread", "Items", "", "Item Name"]
            .map(WolfString::new)
            .to_vec();
        let mut append = write.clone();
        append.int_args[3] = 0x50212;
        append.str_args[0] = WolfString::new(" Roll");
        let read_row_0 = EventCommand {
            int_args: vec![2, 0, 0, 0x51200, 3_000_001],
            ..name
        };
        world = run_to_end(&[write, append, read_row_0], world);
        assert_eq!(world.variables.string(1), "Bread Roll");
        // Not loaded (system database) or undecoded flags: nothing happens.
        let mut system = owned(17, 0, 5);
        system.int_args[3] = 0x51100;
        let mut odd = owned(17, 0, 5);
        odd.int_args[3] = 0x90000;
        let world = run_to_end(&[system, odd], db_world());
        assert_eq!(quantity(&world, 17), Some(crate::database::DbCell::Int(0)));
    }
}
