//! Event command interpreter: messages (101), choices (102), conditions
//! (111), variable and string operations (121, 122) and map transfers (130).
//!
//! Branches are flat command runs, nested by `branch_depth`. A condition or
//! choice at depth `d` is followed, at depth `d`, by its case markers (`401`
//! with a case number, `420` else, `421` cancel) and a `499` end; each case's
//! body sits at depth `d + 1`. Taking a case jumps past its marker; reaching
//! the next marker at the end of a body jumps past the `499`.
//!
//! Not implemented, and skipped: string conditions (112, no case runs), loops
//! (170 and 179, their body is skipped), 121/122 forms other than those
//! decoded below, and every other opcode.

use wolf_parsers::EventCommand;

use crate::message::display_text_with;
use crate::variables::{Comparison, EventScope, VariableStore};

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
/// Commands 170 and 179: loops, ended by [`OPCODE_LOOP_END`] (not implemented).
pub const OPCODES_LOOP: [u32; 2] = [170, 179];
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

/// Case number of the first choice; choice `i` is case `i + 2`.
const FIRST_CHOICE_CASE: i32 = 2;
/// Condition header bit adding an else case.
const CONDITION_ELSE_FLAG: i32 = 0x10;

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
    /// Index of the `102` command.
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventInterpreter {
    running: Option<RunningEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RunningEvent {
    scope: EventScope,
    commands: Vec<EventCommand>,
    /// Next command to run.
    pc: usize,
    /// The message shown, waiting for confirm (or kept above a choice prompt).
    message: Option<String>,
    choice: Option<ChoicePrompt>,
}

/// Where a branch continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaseTarget {
    Case(i32),
    Else,
    Cancel,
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

    /// The message on screen, if any.
    pub fn message(&self) -> Option<&str> {
        self.running.as_ref()?.message.as_deref()
    }

    /// The open choice prompt, if any.
    pub fn choices(&self) -> Option<&ChoicePrompt> {
        self.running.as_ref()?.choice.as_ref()
    }

    /// Starts `commands` for `scope`'s event (a copy is kept, so the map may
    /// change while it runs), replacing any running event. Nothing runs until
    /// [`Self::resume`].
    pub fn start(&mut self, scope: EventScope, commands: &[EventCommand]) {
        self.running = Some(RunningEvent {
            scope,
            commands: commands.to_vec(),
            pc: 0,
            message: None,
            choice: None,
        });
    }

    /// Runs commands until one needs the host: a message or choice prompt
    /// (waiting for `input` on later calls), a transfer, or the end of the
    /// list. While waiting, calls whose input does not answer return `None`,
    /// as do calls when no event is running.
    pub fn resume(
        &mut self,
        input: ControlInput,
        vars: &mut VariableStore,
    ) -> Option<InterpreterSignal> {
        let event = self.running.as_mut()?;
        // A message dismissed this call stays up if a choice follows it.
        let mut dismissed = None;
        if let Some(prompt) = &mut event.choice {
            let target = answer_choice(prompt, input)?;
            let at = prompt.at;
            event.choice = None;
            event.message = None;
            event.pc = jump_to_case(&event.commands, at, Some(target));
        } else if event.message.is_some() {
            if !input.confirm {
                return None;
            }
            dismissed = event.message.take();
        }

        while let Some(command) = event.commands.get(event.pc) {
            let at = event.pc;
            event.pc += 1;
            let carried = dismissed.take();
            match command.command_type {
                OPCODE_MESSAGE => {
                    let raw = command.str_args.first().map_or("", |s| s.as_str());
                    let text = substituted(raw, vars, event.scope);
                    event.message = Some(text.clone());
                    return Some(InterpreterSignal::ShowMessage(text));
                }
                OPCODE_CHOICES => {
                    let Some(prompt) = choice_prompt(command, at, vars, event.scope) else {
                        event.pc = jump_to_case(&event.commands, at, None);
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
                    let target = evaluate_condition(command, vars, event.scope);
                    event.pc = jump_to_case(&event.commands, at, target);
                }
                OPCODE_STRING_CONDITION => {
                    event.pc = jump_to_case(&event.commands, at, None);
                }
                OPCODE_VARIABLE => apply_variable_operation(command, vars, event.scope),
                OPCODE_STRING => apply_string_operation(command, vars),
                OPCODE_TRANSFER => {
                    if let Some(signal) = transfer_signal(command) {
                        return Some(signal);
                    }
                }
                OPCODE_CASE | OPCODE_ELSE | OPCODE_CANCEL => {
                    // The end of the case body that ran: skip the others.
                    event.pc = end_of_branch(&event.commands, at);
                }
                opcode if OPCODES_LOOP.contains(&opcode) => {
                    event.pc = end_of_loop(&event.commands, at);
                }
                _ => {}
            }
        }
        self.running = None;
        Some(InterpreterSignal::Completed)
    }
}

/// `raw` as display text, with `\v[n]`, `\self[n]` and `\s[n]` replaced by
/// normal variable `n`, `scope`'s self variable `n` and string variable `n`.
pub fn substituted(raw: &str, vars: &VariableStore, scope: EventScope) -> String {
    display_text_with(raw, |name, arg| {
        let n: u32 = arg.trim().parse().ok()?;
        match name {
            "v" => Some(vars.globals.get(&n).copied().unwrap_or(0).to_string()),
            "self" => Some(vars.self_var(scope, usize::try_from(n).ok()?).to_string()),
            "s" => Some(vars.string(n).to_owned()),
            _ => None,
        }
    })
}

/// The prompt for command 102: `int_args[0]` holds the choice count (low
/// nibble) and the cancel rule (high nibble); `str_args` the choice texts.
/// Choices whose text is empty once substituted are hidden ("If the string is
/// blank, it won't be displayed in the choices", Sample Game "Cook"); `None`
/// when none is left. Alignment tags (`<C>`, `<L>`, `<R>`) are dropped.
fn choice_prompt(
    command: &EventCommand,
    at: usize,
    vars: &VariableStore,
    scope: EventScope,
) -> Option<ChoicePrompt> {
    let header = command.int_args.first().copied().unwrap_or(0);
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    let (mut options, mut cases) = (Vec::new(), Vec::new());
    for (case, raw) in (FIRST_CHOICE_CASE..).zip(command.str_args.iter().take(count)) {
        let text = substituted(raw.as_str(), vars, scope);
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
fn evaluate_condition(
    command: &EventCommand,
    vars: &VariableStore,
    scope: EventScope,
) -> Option<CaseTarget> {
    let args = &command.int_args;
    let header = args.first().copied()?;
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    for (n, condition) in (1..).zip(args[1..].chunks_exact(3).take(count)) {
        let left = vars.get_int(scope, condition[0]);
        let right = vars.get_int(scope, condition[1]);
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

/// Past the `499` of the branch whose case marker is at `marker`.
fn end_of_branch(commands: &[EventCommand], marker: usize) -> usize {
    jump_to_case(commands, marker, None)
}

/// Past the `498` ending the loop opened at `opener` (its body is deeper).
fn end_of_loop(commands: &[EventCommand], opener: usize) -> usize {
    let depth = commands.get(opener).map_or(0, |c| c.branch_depth);
    for (index, command) in commands.iter().enumerate().skip(opener + 1) {
        if command.branch_depth <= depth {
            let is_end = command.branch_depth == depth && command.command_type == OPCODE_LOOP_END;
            return if is_end { index + 1 } else { index };
        }
    }
    commands.len()
}

/// Command 121: `[dest, a, b, flags]`. Bits 12..16 of `flags` combine `a` and
/// `b` (`0` +, `1` -, `2` *, `3` /, `4` %); bits 8..12 apply the result to
/// `dest` (`0` =, `1` +=, `2` -=, `3` *=, `4` /=, `5` %=, `6` at least,
/// `7` at most, `8` absolute value). Decoded from the comments next to the
/// Sample Game's 4,148 variable operations (for example "Add 1 and divide by
/// 2 to get the remainder" is `0x100` then `0x500`). Arithmetic wraps.
///
/// Skipped, as not decoded: any low-byte flag, a fifth argument (ranges),
/// other operators (including `6`, random), and division or remainder by 0.
fn apply_variable_operation(command: &EventCommand, vars: &mut VariableStore, scope: EventScope) {
    let [dest, a, b, flags] = command.int_args[..] else {
        return;
    };
    if flags & !0xFF00 != 0 {
        return;
    }
    let (a, b) = (vars.get_int(scope, a), vars.get_int(scope, b));
    let value = match (flags >> 12) & 0x0F {
        0 => Some(a.wrapping_add(b)),
        1 => Some(a.wrapping_sub(b)),
        2 => Some(a.wrapping_mul(b)),
        3 => (b != 0).then(|| a.wrapping_div(b)),
        4 => (b != 0).then(|| a.wrapping_rem(b)),
        _ => None,
    };
    let Some(value) = value else {
        return;
    };
    let current = vars.get_int(scope, dest);
    let result = match (flags >> 8) & 0x0F {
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
    };
    if let Some(result) = result {
        vars.set_int(scope, dest, result);
    }
}

/// Command 122 in its plain form, `[dest, 0, ..]`: string variable `dest`
/// becomes `str_args[0]` (Sample Game "Cook" sets a choice text this way).
/// Other forms are skipped.
fn apply_string_operation(command: &EventCommand, vars: &mut VariableStore) {
    let (Some(&dest), Some(0)) = (command.int_args.first(), command.int_args.get(1).copied())
    else {
        return;
    };
    let text = command.str_args.first().map_or("", |s| s.as_str());
    vars.set_string(dest, text);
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
    use crate::test_support::{command, message};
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
    fn run(commands: &[EventCommand]) -> (EventInterpreter, VariableStore) {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        (interpreter, VariableStore::new())
    }

    /// Resumes until the event completes, confirming every message, and
    /// returns the messages shown.
    fn messages(interpreter: &mut EventInterpreter, vars: &mut VariableStore) -> Vec<String> {
        let mut shown = Vec::new();
        let mut input = NONE;
        while let Some(signal) = interpreter.resume(input, vars) {
            match signal {
                InterpreterSignal::ShowMessage(text) => shown.push(text),
                InterpreterSignal::Completed => break,
                other => panic!("unexpected {other:?}"),
            }
            input = ControlInput::CONFIRM;
        }
        shown
    }

    /// Runs `commands` with `vars` and returns the messages shown.
    fn messages_with(commands: &[EventCommand], mut vars: VariableStore) -> Vec<String> {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, commands);
        messages(&mut interpreter, &mut vars)
    }

    #[test]
    fn idle_interpreter_does_nothing() {
        let mut interpreter = EventInterpreter::new();
        let mut vars = VariableStore::new();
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
        let mut vars = VariableStore::new();
        vars.set_int(SCOPE, 1_100_001, 12);
        vars.set_int(SCOPE, 2_000_003, -5);
        vars.set_string(3_000_000, "Wolfarl");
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
        let mut vars = VariableStore::new();
        vars.set_int(SCOPE, 1_100_000, initial);
        vars.set_int(SCOPE, 2_000_001, 6);
        let mut interpreter = EventInterpreter::new();
        interpreter.start(SCOPE, &[command(121, &[1_100_000, a, b, flags])]);
        interpreter.resume(NONE, &mut vars);
        vars.get_int(SCOPE, 1_100_000)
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
        let mut vars = VariableStore::new();
        let mut interpreter = EventInterpreter::new();
        let range = command(121, &[1_100_000, 5, 0, 0x10000, 3]);
        interpreter.start(SCOPE, &[range, command(121, &[1_600_000, 5, 0, 0])]);
        interpreter.resume(NONE, &mut vars);
        assert_eq!(vars, VariableStore::new());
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
        assert_eq!(vars.string(0), "Eat here (Learn a skill)");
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
        assert_eq!(vars.string(0), "", "the append form is skipped");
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
            messages_with(&door(), VariableStore::new()),
            ["locked", "after"]
        );
        let mut vars = VariableStore::new();
        vars.set_int(SCOPE, 1_100_000, 3);
        assert_eq!(messages_with(&door(), vars), ["open", "after"]);
        // Neither holds: straight to the end.
        let mut vars = VariableStore::new();
        vars.set_int(SCOPE, 1_100_000, -1);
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
                let mut vars = VariableStore::new();
                vars.set_int(SCOPE, 2_000_000, *value);
                let got = messages_with(&branch(operator), vars);
                assert_eq!(
                    got,
                    [if holds { "yes" } else { "no" }],
                    "op {operator}, V0 = {value}"
                );
            }
        }
        // Both sides resolve references: V0 > V1.
        let mut vars = VariableStore::new();
        vars.set_int(SCOPE, 2_000_000, 5);
        vars.set_int(SCOPE, 2_000_001, 4);
        let compare = [
            command(111, &[1, 2_000_000, 2_000_001, 0]),
            command(401, &[1]),
            at(1, message("greater")),
            command(499, &[]),
        ];
        assert_eq!(messages_with(&compare, vars), ["greater"]);
        // Unknown operators never hold.
        assert_eq!(messages_with(&branch(9), VariableStore::new()), ["no"]);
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
            messages_with(&commands, VariableStore::new()),
            ["outer", "end"]
        );
        let mut vars = VariableStore::new();
        vars.set_int(SCOPE, 2_000_001, 1);
        assert_eq!(messages_with(&commands, vars), ["inner", "outer", "end"]);
        let mut vars = VariableStore::new();
        vars.set_int(SCOPE, 2_000_000, 1);
        assert_eq!(messages_with(&commands, vars), ["else", "end"]);
    }

    #[test]
    fn unimplemented_blocks_are_skipped() {
        let commands = [
            command(112, &[17, 3_000_000]),
            command(401, &[1]),
            at(1, message("string case")),
            command(420, &[0]),
            at(1, message("string else")),
            command(499, &[]),
            command(170, &[]),
            at(1, message("loop body")),
            command(498, &[]),
            message("after"),
        ];
        assert_eq!(messages_with(&commands, VariableStore::new()), ["after"]);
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

        let mut vars = VariableStore::new();
        vars.set_string(3_000_000, "Eat here");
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
            messages_with(&empty, VariableStore::new()),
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
}
