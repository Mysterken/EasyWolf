//! Control-flow commands: conditions, loops, labels, cases, common event and map event calls.

use super::*;
use crate::camera_axes::{AxesSlot, NO_AXES};
use crate::event::active_record_page_index;

/// The target of command 211 or 210, already resolved as a reference,
/// in the running interpreter whose top frame runs
/// `common_event`, with `count` common events:
/// - below 500,000: a map event ID (negative IDs name none);
/// - 500,000 up to 600,000: common event `target % 500000`;
/// - from 600,000: relative, `600100` being the running common event (-1
///   outside one): `current + target - 600100`, clamped to
///   `0..=count - 1` (negative first, then the last), then `% 500000`.
///
/// The common event is not checked against the list here: 211 checks none
/// at all (the runner starts it only if it exists), 210 shows an error and
/// calls nothing when it is not below `count`.
pub(super) fn event_target(target: i32, common_event: Option<u32>, count: usize) -> EventTarget {
    if target < COMMON_EVENT_BASE {
        return u32::try_from(target).map_or(EventTarget::None, EventTarget::MapEvent);
    }
    let id = if target >= RELATIVE_COMMON_EVENT_BASE {
        let current = common_event
            .and_then(|id| i32::try_from(id).ok())
            .unwrap_or(-1);
        let wanted = current
            .wrapping_add(target)
            .wrapping_sub(RELATIVE_COMMON_EVENT_SELF)
            .max(0);
        let last = i32::try_from(count).unwrap_or(i32::MAX).saturating_sub(1);
        wanted.min(last).wrapping_add(COMMON_EVENT_BASE)
    } else {
        target
    };
    u32::try_from(id % COMMON_EVENT_BASE).map_or(EventTarget::None, EventTarget::CommonEvent)
}
/// Records `command`, skipped at `location` (`(common event, map event,
/// index)`), unless that place was reported before.
pub(super) fn report(
    unsupported: &mut Vec<UnsupportedCommand>,
    reported: &mut HashSet<(Option<u32>, Option<EventScope>, usize)>,
    command: &EventCommand,
    (common_event, scope, index): (Option<u32>, EventScope, usize),
) {
    // A common event's command is the same place whichever map event runs it.
    let key = (common_event, common_event.is_none().then_some(scope), index);
    if reported.insert(key) {
        log::warn!(
            "unsupported command {} {:?} (common event {:?}, event {}, index {}): skipped",
            command.command_type,
            command.int_args,
            common_event,
            scope.event_id,
            index
        );
        unsupported.push(UnsupportedCommand {
            opcode: command.command_type,
            int_args: command.int_args.clone(),
            scope,
            common_event,
            index,
        });
    }
}
/// Pops the top frame, handing a common event's return value to its
/// caller; the event completes when no frame is left.
pub(super) fn return_from_frame(
    event: &mut RunningEvent,
    vars: &mut VariableStore,
    selves: &mut CommonSelves,
    dbs: &mut Databases,
    party: &mut Party,
    trace: &TraceHandle,
    map_info: &MapInfo,
) {
    let Some(finished) = event.frames.pop() else {
        return;
    };
    if let Some(outer) = finished.outer_event_id {
        event.scope.event_id = outer;
    }
    let (Some((index, destination)), Some(callee)) = (finished.returns, finished.common_event)
    else {
        return;
    };
    let Some(caller) = event.frames.last_mut() else {
        return;
    };
    // Read before the caller's variables are borrowed: a recursive call
    // shares them.
    let cself = selves.get_mut(callee);
    let value = if COMMON_SELF_STRINGS.contains(&index) {
        DbCell::Str(cself.string(index).to_owned())
    } else {
        DbCell::Int(cself.int(index))
    };
    let mut scope = Scope {
        vars,
        common_selves: selves,
        current_common_event: caller.common_event,
        event: map_info.current_scope(event.scope),
        dbs,
        party,
        trace: Some(trace),
    };
    match value {
        DbCell::Str(text) => scope.set_string(destination, &text),
        DbCell::Int(number) => scope.set_int(destination, number),
    };
}
/// A 210 / 300 call about to enter its callee: the arguments, resolved in
/// the caller's scope, wait to be written into the callee's common self
/// variables.
pub(super) struct Call {
    pub(super) frame: Frame,
    /// `C[0..n]`: the numbers the call gives. The callee's other numeric
    /// slots, and its declared defaults, are not written.
    pub(super) numbers: Vec<i32>,
    /// `C[5..5 + s]`: the strings passed.
    pub(super) strings: Vec<String>,
}
impl Call {
    /// Writes the arguments the call gives into the callee's common self
    /// variables (its other variables keep their values, as in `Game.exe`,
    /// which writes only the given arguments) and returns its frame.
    pub(super) fn enter(self, selves: &mut CommonSelves, vars: &mut VariableStore) -> Frame {
        if let Some(id) = self.frame.common_event {
            let cself = selves.get_mut(id);
            for (slot, &value) in self.numbers.iter().enumerate() {
                cself.set_int(slot, value);
                let written = AxesSlot::CommonSelf {
                    common_event: id,
                    slot,
                };
                vars.camera_tags.set(Some(written), NO_AXES);
            }
            for (j, text) in self.strings.iter().enumerate() {
                cself.set_string(COMMON_SELF_STRINGS.start.saturating_add(j), text);
            }
        }
        self.frame
    }
}
/// The frame for a 210 or 300 call from a frame running `common_event`, or
/// `None` when the callee is unknown.
///
/// 210 names the callee by `int_args[0]`, resolved as a reference and then
/// as [`event_target`] (Sample Game CE 127 line 136 calls `[C24, 0]` after
/// adding 500,000 to `C[24]`; CE 75 calls itself with `600100`). Calls to
/// map events (below 500,000) are [`map_event_call`]'s. `int_args[1]` packs the call: bits 0..4 the numeric argument count `n`,
/// bits 4..8 the string argument count `s`, bit `12 + j` string argument `j`
/// given literally (in `str_args`, after the callee name for 300) rather
/// than as a reference, and bit 24 a return destination. `int_args[2..]`
/// then holds `n` numbers, `s` string references (placeholders when
/// literal) and the destination. Checked against the declared argument
/// counts of every callee in the Sample Game. Numbers resolve in the
/// caller's scope, as do the value codes of literal strings, whose other text
/// codes are compiled ([`encode_markers`]). Only the
/// arguments given are written: `Game.exe` never applies the callee's
/// declared defaults at a call, so the other numeric slots keep their values.
/// Command 242's arguments: layer, x, y, width, height, chip.
pub(super) const OVERWRITE_ARGS: usize = 6;
/// Whether command 300's expanded name matches a common event.
pub(super) fn named_event_exists(
    command: &EventCommand,
    caller: &Scope<'_>,
    events: &CommonEvents,
) -> bool {
    called_name(command, caller).is_some_and(|name| events.by_name(&name).is_some())
}
/// Command 210's call of a map event: the target is `int_args[0]` resolved as
/// a reference, below 500,000 a map event ID of the map shown (`-1` the
/// running event), and `int_args[1]` the page, resolved as a reference and
/// 0 when left out. Game.exe's handler reads the page from the second
/// argument after the opcode, which is `int_args[1]` here.
///
/// `None` when the target is not a map event (a common event, or an ID
/// below -1, which are [`call_frame`]'s). `Some(None)` when the event, or
/// its page, is not on the map: Game.exe's routine leaves with status 1,
/// so the command is understood and does nothing. `Some(Some((id, page, commands)))`
/// when there is a page `page` of event `id` to run.
pub(super) fn map_event_call(
    command: &EventCommand,
    caller: &Scope<'_>,
    map: &MapInfo,
    this_event: Option<u32>,
) -> Option<Option<(u32, usize, Arc<CommandList>)>> {
    let args = &command.int_args;
    let target = caller.get_int(*args.first()?);
    if target >= COMMON_EVENT_BASE {
        return None;
    }
    let id = match target {
        -1 => this_event,
        _ => Some(u32::try_from(target).ok()?),
    };
    let page = args.get(1).map_or(0, |&raw| caller.get_int(raw));
    let Some((id, record)) = id.and_then(|id| map.pages.event(id).map(|record| (id, record)))
    else {
        return Some(None);
    };
    // A negative page index calls the page the event shows now; with none in force, nothing.
    let index = if page < 0 {
        active_record_page_index(record, caller.vars, map.map_id)
    } else {
        usize::try_from(page).ok()
    };
    let commands = index
        .and_then(|index| record.pages.get(index).map(|page| (id, index, page)))
        .map(|(id, index, page)| (id, index, Arc::clone(&page.commands)))
        .filter(|(_, _, commands)| !commands.is_empty());
    Some(commands)
}
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the argument counts are 4-bit fields and `j` is below MAX_STRING_ARGS (5), so the indices `literal_offset + j`, `numbers + j` and `numbers + strings` stay under 64 and the shift count `12 + j` under 32"
)]
pub(super) fn call_frame(
    command: &EventCommand,
    caller: &Scope<'_>,
    common_event: Option<u32>,
    events: &CommonEvents,
) -> Option<Call> {
    let args = &command.int_args;
    let callee = if command.command_type == OPCODE_CALL {
        let target = caller.get_int(*args.first()?);
        let EventTarget::CommonEvent(id) = event_target(target, common_event, events.len()) else {
            return None;
        };
        events.get(id)?
    } else {
        events.by_name(&called_name(command, caller)?)?
    };
    let header = args.get(1).copied().unwrap_or(0);
    let numbers = usize::try_from(header & 0x0F).unwrap_or(0);
    let strings = usize::try_from((header >> 4) & 0x0F).unwrap_or(0);
    let values = args.get(2..).unwrap_or(&[]);
    // `Game.exe` reads literal `j` as `str_args.at(j + 1)` in both 210
    // and 300: slot 0 is the called event's
    // name, empty in 210. Hand-built commands without that slot
    // start at 0.
    let literal_offset = usize::from(command.str_args.len() > strings);

    let number_args: Vec<i32> = values
        .iter()
        .take(numbers.min(MAX_NUMBER_ARGS))
        .map(|&raw| caller.get_int(raw))
        .collect();
    let mut string_args = Vec::new();
    for j in 0..strings.min(MAX_STRING_ARGS) {
        let literal = header & (1 << (12 + j)) != 0;
        let text = if literal {
            // The WOLF RPG runtime compiles a literal like command 122
            // does, in the caller's scope: "\\cself[9]?" reaches the
            // callee as "Skills?", and formatting codes as markers.
            command
                .str_args
                .get(literal_offset + j)
                .map(|s| encode_markers(s.as_str(), |name, arg| caller.value(name, arg)))
        } else {
            values
                .get(numbers + j)
                .and_then(|&raw| caller.get_string(raw))
        };
        string_args.push(text.unwrap_or_default());
    }
    let destination = (header & CALL_RETURN_FLAG != 0)
        .then(|| values.get(numbers + strings).copied())
        .flatten();
    let mut frame = Frame::new(
        Arc::clone(&callee.commands),
        FrameSource::CommonEvent(callee.id),
    );
    frame.returns = callee.return_index.zip(destination);
    Some(Call {
        frame,
        numbers: number_args,
        strings: string_args,
    })
}
/// The index just past the `212` label that the `213` `jump` names, in the
/// same command list; `None` when there is none. Both names are expanded:
/// "Return Point \cself[40]" jumps to "Return Point 1" when `C[40]` is 1.
/// Each of the Sample Game's 134 jumps names exactly one label of its own
/// event. Not emulated: the editor's caution that a jump into a branch of a
/// condition with an else case runs the else case after it.
pub(super) fn find_label(
    jump: &EventCommand,
    commands: &[EventCommand],
    scope: &Scope<'_>,
) -> Option<usize> {
    let name = |command: &EventCommand| {
        let raw = command.str_args.first().map_or("", |s| s.as_str());
        scope.expanded(raw).plain()
    };
    let wanted = name(jump);
    commands
        .iter()
        .position(|c| c.command_type == OPCODE_LABEL && name(c) == wanted)
        .map(|index| index.saturating_add(1))
}
/// What a 213 at `at` jumping to `target` (the command after its label) does to the loop stack,
/// as Game.exe does: the loop stack pops one loop for each loop
/// around the jump but not the label (innermost first), then pushes each
/// loop around the label but not the jump (outermost first). Game.exe
/// matches loops by their place in the list, not by what ran: a loop
/// entered this way starts afresh, forever for a 170 (count 2,000,000,000)
/// and on its last pass for a 179 (count 0, ended by its `498`), whatever
/// count it had when a jump left it.
fn jump_plan(commands: &CommandList, at: usize, target: usize) -> JumpPlan {
    let label = target.saturating_sub(1);
    let around = |opener: usize, end: usize, at: usize| opener < at && at < end;
    let mut pops: usize = 0;
    let mut pushes = Vec::new();
    for (opener, command) in commands.iter().enumerate().take(at.max(label)) {
        let remaining = match command.command_type {
            OPCODE_LOOP => None,
            OPCODE_LOOP_COUNT => Some(1),
            _ => continue,
        };
        let Some(end) = loop_end(commands, opener) else {
            continue;
        };
        let (around_jump, around_label) = (around(opener, end, at), around(opener, end, label));
        if around_jump == around_label {
            continue;
        }
        if around_jump {
            pops = pops.saturating_add(1);
        } else {
            pushes.push(OpenLoop {
                opener,
                end,
                remaining,
            });
        }
    }
    JumpPlan {
        target,
        pops,
        pushes,
    }
}

/// Runs a 213 at `at` jumping to `target` (see [`jump_plan`]).
pub(super) fn jump_to_label(frame: &mut Frame, at: usize, target: usize) {
    let plan = jump_plan(&frame.commands, at, target);
    plan.apply(frame);
}

/// The effect of one 213 on its frame: where it lands and how it changes the loop stack. It
/// depends on the command list alone, so it is worked out once per jump of a frame when every
/// label name is plain text ([`JumpCache`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct JumpPlan {
    /// The command after the label.
    target: usize,
    /// Loops left, innermost first.
    pops: usize,
    /// Loops entered, outermost first.
    pushes: Vec<OpenLoop>,
}

impl JumpPlan {
    fn apply(&self, frame: &mut Frame) {
        self.apply_to(&mut frame.loops, &mut frame.pc);
    }

    fn apply_to(&self, loops: &mut Vec<OpenLoop>, pc: &mut usize) {
        for _ in 0..self.pops {
            loops.pop();
        }
        loops.extend(self.pushes.iter().copied());
        *pc = self.target;
    }
}

/// What a jump (by the index of its 213) was found to do in a frame whose labels are all plain
/// text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CachedJump {
    /// The jump or a label of the list has a name that depends on variables: the jump is
    /// resolved every time.
    Dynamic,
    /// The jump's effect, or `None` when no label has its name (a silent no-op).
    Static(Option<JumpPlan>),
}

/// The jumps of one [`Frame`] already resolved. A frame's command list does not change, and a
/// name without text codes expands to itself, so a jump among plain names always lands on the
/// same label: the scan of the list for the label, and for the loops the jump crosses, is
/// done once for each jump, not each time it runs (a game's loop made of 213s runs them a
/// thousand times a tick). Never part of what two frames are equal by.
#[derive(Debug, Clone, Default)]
pub(super) struct JumpCache(pub(super) std::collections::HashMap<usize, CachedJump>);

impl PartialEq for JumpCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for JumpCache {}

/// Whether text expands to itself: no value or format code (`\`), no compiled marker (`\u{1}`), no
/// alignment tag (`<`) and no line break, which [`expand`] would read.
fn is_plain_name(raw: &str) -> bool {
    !raw.contains(['\\', '<', '\u{1}', '\r', '\n'])
}

/// The name of the label a 213 asks for, or a 212 carries.
fn raw_name(command: &EventCommand) -> &str {
    command.str_args.first().map_or("", |s| s.as_str())
}

/// Runs the 213 `command` at `at` of `frame`: to the label of its name, if the list has one.
/// Game.exe returns true without touching the loop stack when no label matches: a silent
/// no-op.
pub(super) fn run_jump(frame: &mut Frame, at: usize, command: &EventCommand, scope: &Scope<'_>) {
    match frame.jumps.0.get(&at) {
        Some(CachedJump::Static(Some(plan))) => {
            plan.apply_to(&mut frame.loops, &mut frame.pc);
            return;
        }
        Some(CachedJump::Static(None)) => return,
        Some(CachedJump::Dynamic) => {}
        None => {
            let commands = Arc::clone(&frame.commands);
            let labels = commands.iter().filter(|c| c.command_type == OPCODE_LABEL);
            if is_plain_name(raw_name(command))
                && labels.clone().all(|c| is_plain_name(raw_name(c)))
            {
                let wanted = raw_name(command);
                let target = commands
                    .iter()
                    .position(|c| c.command_type == OPCODE_LABEL && raw_name(c) == wanted)
                    .map(|index| index.saturating_add(1));
                let plan = target.map(|target| jump_plan(&commands, at, target));
                if let Some(plan) = &plan {
                    plan.apply(frame);
                }
                frame.jumps.0.insert(at, CachedJump::Static(plan));
                return;
            }
            frame.jumps.0.insert(at, CachedJump::Dynamic);
        }
    }
    let commands = Arc::clone(&frame.commands);
    if let Some(target) = find_label(command, &commands, scope) {
        jump_to_label(frame, at, target);
    }
}
/// Opens the loop at `at`: forever (170, `count` `None`) or `count` times
/// (179). Skipped when its end is missing or the count is not positive.
pub(super) fn open_loop(frame: &mut Frame, at: usize, count: Option<i32>) {
    let Some(end) = loop_end(&frame.commands, at) else {
        frame.pc = skip_block(&frame.commands, at);
        return;
    };
    if count.is_some_and(|count| count <= 0) {
        frame.pc = end.saturating_add(1);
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
pub(super) fn close_loop(frame: &mut Frame, at: usize) {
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
            *remaining = remaining.saturating_sub(1);
            frame.pc = open.opener.saturating_add(1);
        }
        None => frame.pc = open.opener.saturating_add(1),
    }
}
/// Index of the `498` closing the loop opened at `opener`: the first
/// command after it back at the opener's depth.
pub(super) fn loop_end(commands: &CommandList, opener: usize) -> Option<usize> {
    let depth = commands.get(opener)?.branch_depth;
    let index = commands.block_end(opener);
    let command = commands.get(index)?;
    (command.branch_depth == depth && command.command_type == OPCODE_LOOP_END).then_some(index)
}
/// The first command after the block opened at `opener` (its body is deeper).
pub(super) fn skip_block(commands: &CommandList, opener: usize) -> usize {
    commands.block_end(opener)
}
/// The prompt for command 102: `int_args[0]` holds the choice count (low
/// nibble) and the cancel rule (high nibble); `str_args` the choice texts.
/// Choices whose text is empty once substituted are hidden ("If the string is
/// blank, it won't be displayed in the choices", Sample Game "Cook"); `None`
/// when none is left. A choice keeps the alignment of its first line as a
/// `<C>` or `<R>` tag (left is the default): the window places the row
/// by it.
///
/// The cursor opens where system variable 7 "Initial Choice" says, which the
/// window takes and resets to 0 every time it opens: a
/// number past the last choice sits on the last one, a negative one on the
/// first, and a hidden choice is passed over for the next shown one, wrapping.
pub(super) fn choice_prompt(
    command: &EventCommand,
    at: usize,
    scope: &mut Scope<'_>,
    compat: CompatProfile,
) -> Option<ChoicePrompt> {
    let header = command.int_args.first().copied().unwrap_or(0);
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    let initial = scope.vars.system_var(SYSTEM_INITIAL_CHOICE);
    scope.vars.system.insert(SYSTEM_INITIAL_CHOICE, 0);
    let (mut options, mut colors, mut images, mut cases) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut styles = Vec::new();
    // Per choice as written, shown or hidden.
    let mut shown = Vec::new();
    // System strings 40..49 are cleared, then take each option's expanded text, codes kept,
    // at the option's own index.
    for n in 0..SYSTEM_STRING_CHOICE_COUNT {
        scope
            .vars
            .set_system_string(SYSTEM_STRING_FIRST_CHOICE.saturating_add(n), String::new());
    }
    // The rows are one text in Game.exe's window: a font or size code holds for the rows after it.
    let mut held_style = (None, None);
    for (index, (case, raw)) in (FIRST_CHOICE_CASE..)
        .zip(command.str_args.iter().take(count))
        .enumerate()
    {
        // An option is empty when its text is, codes and all: one made of an inline image
        // only is shown. An alignment tag alone (`<C>`) is still blank, as the Title menu
        // relies on.
        let with_codes = expand_values(raw.as_str(), |name, arg| scope.value(name, arg));
        let expanded = scope.text_lines(raw.as_str(), compat);
        let text = expanded.plain();
        let left_tag = with_codes.contains("<L>");
        let visible = !with_codes
            .replace("<C>", "")
            .replace("<R>", "")
            .replace("<L>", "")
            .is_empty();
        if let Ok(n) = u32::try_from(index)
            && n < SYSTEM_STRING_CHOICE_COUNT
        {
            scope
                .vars
                .set_system_string(SYSTEM_STRING_FIRST_CHOICE.saturating_add(n), with_codes);
        }
        shown.push(visible);
        if visible {
            options.push(match expanded.lines.first().map(|line| line.align) {
                Some(Align::Center) => format!("<C>{text}"),
                Some(Align::Right) => format!("<R>{text}"),
                // The alignment holds for the rows after it, so a `<L>` that ends it is kept.
                _ if left_tag => format!("<L>{text}"),
                _ => text,
            });
            colors.push(choice_colors(&expanded));
            images.push(choice_images(&expanded));
            styles.push(carry_choice_style(
                &mut held_style,
                choice_styles(&expanded),
            ));
            cases.push(case);
        }
    }
    let mut cursor = usize::try_from(initial)
        .unwrap_or(0)
        .min(shown.len().saturating_sub(1));
    if let Some(enabled) = (0..shown.len())
        .filter_map(|step| cursor.saturating_add(step).checked_rem(shown.len()))
        .find(|&index| shown.get(index).copied().unwrap_or(false))
    {
        cursor = enabled;
    }
    // The shown choices before it.
    let cursor = shown.iter().take(cursor).filter(|&&shown| shown).count();
    (!options.is_empty()).then_some(ChoicePrompt {
        options,
        colors,
        images,
        styles,
        cursor,
        cancel: ChoiceCancel::from_code((header >> 4) & 0x0F),
        cases,
        at,
        opening: CHOICE_OPENING_UPDATES,
    })
}
/// Command 112, confirmed in Game.exe: `int_args[0]`
/// holds the condition count (low nibble) and the else flag (`0x10`), as in
/// 111; then one descriptor per condition `i`:
///
/// - bits 0..24: the string tested, a variable reference (`C[9]` is
///   `1600009`);
/// - bits 24..28: `0` compares it with the literal `str_args[i]`, any other
///   value with the string `int_args[count + 1 + i]` refers to;
/// - bits 28..32: the operator ([`string_holds`]).
///
/// The right side's value codes are expanded first and its text codes
/// compiled to markers (as 122 does, [`encode_markers`]), whether literal or
/// read from a variable, so `\!` equals a string 122 stored; for operator 6 only
/// those inside `<<..>>` ([`expand_regex_values`]). The left
/// side is used as it is. The first condition that holds picks case
/// `i + 1`; with none, the else case if flagged.
///
/// Operators 4..=6 came with Ver 3.50
/// ([`CompatProfile::string_condition_extended_operators`]): before it they
/// are past Game.exe's table and never hold.
///
/// `None` (skipped) when a side does not name a string (how Game.exe reads
/// a number as a string is not confirmed) or for an operator above 6.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "`count` is a 4-bit field (at most 15), so `1 + i`, `1 + count + i` and `i + 1` stay under 64"
)]
pub(super) fn evaluate_string_condition(
    command: &EventCommand,
    scope: &Scope<'_>,
    compat: CompatProfile,
) -> Option<Option<CaseTarget>> {
    let args = &command.int_args;
    let header = args.first().copied()?;
    let count = usize::try_from(header & 0x0F).unwrap_or(0);
    for i in 0..count {
        let descriptor = *args.get(1 + i)?;
        let left = scope.get_string(descriptor & 0x00FF_FFFF)?;
        let right = if (descriptor >> 24) & 0x0F == 0 {
            command
                .str_args
                .get(i)
                .map_or("", |s| s.as_str())
                .to_owned()
        } else {
            scope.get_string(*args.get(1 + count + i)?)?
        };
        let op = (descriptor >> 28) & 0x0F;
        let value = |name: &str, arg: &str| scope.value(name, arg);
        let holds = if (STRING_FIRST_350_OPERATOR..=STRING_REGEX_MATCH).contains(&op)
            && !compat.string_condition_extended_operators
        {
            false
        } else if op == STRING_REGEX_MATCH {
            regex_matches(&left, &expand_regex_values(&right, value))
        } else {
            string_holds(op, &left, &encode_markers(&right, value))?
        };
        let case = i32::try_from(i + 1).ok()?;
        if holds {
            return Some(Some(CaseTarget::Case(case)));
        }
    }
    Some((header & CONDITION_ELSE_FLAG != 0).then_some(CaseTarget::Else))
}
/// String operator `op` of command 112 (jump table): `0`
/// equal, `1` not equal, `2` `left` contains `right`, `3` starts with it, `4`
/// does not contain it, `5` ends with it. Game.exe compares bytes (`find`
/// on the Shift-JIS strings); this compares the decoded text. Its search
/// finds nothing for an empty `right` (it returns `npos` at once), so an
/// empty `right` is not contained, started or ended with: `2`, `3` and `5`
/// are false and `4` true. `None` for 6 ([`regex_matches`]) and above.
pub(super) fn string_holds(op: i32, left: &str, right: &str) -> Option<bool> {
    let searchable = !right.is_empty();
    Some(match op {
        0 => left == right,
        1 => left != right,
        2 => searchable && left.contains(right),
        3 => searchable && left.starts_with(right),
        4 => !searchable || !left.contains(right),
        5 => searchable && left.ends_with(right),
        _ => return None,
    })
}
/// The first string operator of command 112 that Ver 3.50 added (does not contain).
const STRING_FIRST_350_OPERATOR: i32 = 4;
/// Operator 6 of command 112: the regular expression match.
pub(super) const STRING_REGEX_MATCH: i32 = 6;
/// Command 112's operator 6: whether all of `text` matches
/// `pattern`. Game.exe widens both strings, builds a
/// `std::wregex` from the pattern with the default (ECMAScript) syntax
/// and calls `std::regex_match`
/// (`_Matcher::_Match` with `_Full` set), so a pattern found inside the text
/// is not enough: `"W.*"` holds for `"Wolf"`, `"ol"` does not.
///
/// An invalid pattern throws `std::regex_error`; the handler's catch block
/// shows the error text and goes on with the next condition,
/// this one not holding. Patterns are read by the `regex` crate, which
/// rejects what it lacks (backreferences, lookaround): those conditions do
/// not hold either. Classes such as `\d` and `\w` follow Unicode here; what
/// `regex_traits<wchar_t>` puts in them is not confirmed.
pub(super) fn regex_matches(text: &str, pattern: &str) -> bool {
    // Checked alone first (in the cache): wrapping an unbalanced pattern (`a)|(b`) could
    // make it valid.
    crate::ecma_regex::with_whole_match(pattern, |whole| {
        whole.is_some_and(|whole| whole.is_match(text))
    })
}
/// Where a branch opened at `opener` continues for `target`: just past the
/// matching case marker, else past the branch's `499` end.
///
/// The walk steps from marker to marker of the branch ([`CommandList::block_end`]): the case
/// bodies between them, deeper, are passed over without being read.
pub(super) fn jump_to_case(
    commands: &CommandList,
    opener: usize,
    target: Option<CaseTarget>,
) -> usize {
    let depth = commands.get(opener).map_or(0, |c| c.branch_depth);
    let mut index = commands.block_end(opener);
    while let Some(command) = commands.get(index) {
        if command.branch_depth < depth {
            return index;
        }
        let matches = match (command.command_type, target) {
            (OPCODE_CASE, Some(CaseTarget::Case(n))) => command.int_args.first() == Some(&n),
            (OPCODE_ELSE, Some(CaseTarget::Else)) | (OPCODE_CANCEL, Some(CaseTarget::Cancel)) => {
                true
            }
            (OPCODE_CASE | OPCODE_CASE_402 | OPCODE_ELSE | OPCODE_CANCEL, _) => false,
            (OPCODE_BRANCH_END, _) => return index.saturating_add(1),
            // Not a marker at the branch's depth: malformed, resume here.
            _ => return index,
        };
        if matches {
            return index.saturating_add(1);
        }
        index = commands.block_end(index);
    }
    commands.len()
}
/// The π Game.exe's angle functions use (a stored double, less
/// precise than [`std::f64::consts::PI`]).
// The shorter value is the point: it changes truncated results.
#[allow(clippy::approx_constant)]
pub(super) const ANGLE_PI: f64 = 3.141_592_653_5;
