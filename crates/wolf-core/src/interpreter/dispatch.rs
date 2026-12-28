//! The interpreter's dispatch loop (`EventInterpreter::resume`): what the event waits on is
//! answered, then commands run one by one until one needs the host. Each command is routed by its
//! opcode to the step of its domain ([`run_command`]): prompts and input, variables and
//! databases, pictures and screen effects, sound, the map's world and events, saves and the
//! system, and flow control. A step reports how the loop goes on ([`Step`]).

use super::*;

mod audio;
mod flow;
mod prompts;
mod screen;
mod system;
mod variables;
mod world_events;

/// Splits `$world` (a `&mut EventWorld`) into the running frame's scope `$scope` (over the
/// variables, the common selves, the databases, the party and the trace, for the frame and event
/// `$cx` names) and `&mut` bindings of the other fields named.
macro_rules! split_world {
    ($world:expr, $cx:expr => $scope:ident $(, $field:ident)* $(,)?) => {
        let self_scope = $world.map_info.frame_scope(
            $cx.event_scope,
            $cx.entry_map,
            $cx.common_event.is_some(),
        );
        let EventWorld {
            variables,
            common_selves,
            databases,
            party,
            trace,
            $($field,)*
            ..
        } = $world;
        #[allow(unused_mut, reason = "the steps that only read the scope")]
        let mut $scope = Scope {
            vars: variables,
            common_selves,
            current_common_event: $cx.common_event,
            event: self_scope,
            dbs: databases,
            party,
            trace: Some(&*trace),
        };
    };
}
use split_world;

/// How the dispatch loop goes on after a command's step.
#[derive(Debug)]
enum Step {
    /// The command ran (`true`) or is not supported (`false`, reported); the next one follows.
    Ran(bool),
    /// The next command follows at once, the command neither reported nor yielding to a route.
    Next,
    /// The call ends with this answer.
    Yield(Option<InterpreterSignal>),
    /// The event's list is cleared (an end marker) and the call ends with this signal.
    Ended(InterpreterSignal),
    /// A game was loaded: everything the interpreter runs is let go and the call ends with this
    /// signal.
    Loaded(InterpreterSignal),
}

/// One command's run: the command and where it is, what the call carries to it, and the
/// interpreter's own state its step may change.
struct Cmd<'c> {
    command: &'c EventCommand,
    /// The list the command is in.
    commands: &'c Arc<CommandList>,
    /// The command's index in [`Self::commands`].
    at: usize,
    /// How many frames the event has.
    depth: usize,
    /// A message dismissed this call, which stays up if a choice follows it.
    carried: Option<ShownMessage>,
    /// The common event the frame runs (none for a map event).
    common_event: Option<u32>,
    /// The map shown when the running frame was entered.
    entry_map: Option<u32>,
    /// The event's scope as the command began.
    event_scope: EventScope,
    input: &'c ControlInput,
    random: &'c mut SharedRandom,
    sounds: &'c mut Vec<SoundEffect>,
    executed: &'c mut u64,
    unsupported: &'c mut Vec<UnsupportedCommand>,
    anomalies: &'c mut AnomalyCounters,
    reported: &'c mut HashSet<(Option<u32>, Option<EventScope>, usize)>,
    route_yielded: &'c mut bool,
    parallel: bool,
    yield_routes: bool,
    map_page: bool,
}

impl Cmd<'_> {
    /// Where the command is, as [`report`] records it.
    const fn location(&self) -> (Option<u32>, EventScope, usize) {
        (self.common_event, self.event_scope, self.at)
    }

    /// Records the command as unsupported at its place; one that carried arguments also counts a
    /// [`BehaviorAnomaly::SilentGuardDrop`] (every time it runs, not once per place).
    fn report(&mut self) {
        let location = self.location();
        report(self.unsupported, self.reported, self.command, location);
        if !self.command.int_args.is_empty() || !self.command.str_args.is_empty() {
            self.anomalies.record(BehaviorAnomaly::SilentGuardDrop);
        }
    }
}

impl EventInterpreter {
    /// Runs commands until one needs the host: a message or choice prompt
    /// (waiting for `input` on later calls), a wait, a key wait, a transfer,
    /// the end of the event, or [`MAX_COMMANDS_PER_RESUME`] commands. While
    /// waiting, calls whose input does not answer return `None`, as do calls
    /// when no event is running.
    ///
    /// A press that answers a message, choice or key wait is spent: commands
    /// run after it in the same call see it held, not pressed.
    pub fn resume(
        &mut self,
        input: &ControlInput,
        world: &mut EventWorld,
    ) -> Option<InterpreterSignal> {
        // The call a route start ended goes on with the input it had spent. The caller's input is
        // borrowed: it is copied only when a press is spent (or carried) in this call.
        let mut input: Cow<'_, ControlInput> = self
            .carried_input
            .take()
            .map_or(Cow::Borrowed(input), Cow::Owned);
        let event = self.running.as_mut()?;
        // The consumed key is forgotten once it is let go.
        if event
            .consumed_key
            .is_some_and(|code| !key_input::code_is_held(&input, code))
        {
            event.consumed_key = None;
        }
        if event.is_held(world) {
            return None;
        }
        // The generator the variables hold, for the commands that roll.
        let mut random = world.variables.random().share();
        // A message dismissed this call (or closed by `answer_prompt`) stays
        // up if a choice follows it.
        let mut dismissed = event.closed.take();
        let waits = (&mut self.sounds, self.parallel);
        if !answer_waits(event, &mut input, world, waits, &mut dismissed) {
            return None;
        }
        // Backward jumps this call made without yielding, for [`BehaviorAnomaly::TightPollingLoop`].
        let mut backward_jumps = 0_u32;
        // The list of the top frame, kept from one command to the next: a call or a
        // return is what takes another reference to a list.
        let mut running_list: Option<Arc<CommandList>> = None;
        for run in 0..MAX_COMMANDS_PER_RESUME {
            // The checks run again before each command: a 201 or 202 wait or a 162 with
            // "(Wait)" holds the event as soon as it is set. A 180 wait ends the turn itself.
            if run > 0 && event.is_held(world) {
                return None;
            }
            charge_commands(&mut self.executed, &mut world.variables, 1);
            let depth = event.frames.len();
            let Some(frame) = event.frames.last_mut() else {
                return Some(self.complete_event());
            };
            let commands = cached_list(&mut running_list, &frame.commands);
            let Some(command) = commands.get(frame.pc) else {
                return_from_top_frame(event, world);
                continue;
            };
            let at = frame.pc;
            frame.pc = frame.pc.saturating_add(1);
            if does_nothing(command.command_type) && !world.trace.is_on() {
                // A large share of a busy event's commands: run without building a
                // [`Cmd`]. A message dismissed before one ends with it, as with any command.
                dismissed = None;
                note_position(
                    self.executed,
                    &Position {
                        scope: event.scope,
                        common_event: frame.common_event,
                        at,
                        opcode: command.command_type,
                        depth,
                    },
                );
            } else {
                let mut cx = Cmd {
                    command,
                    commands,
                    at,
                    depth,
                    carried: dismissed.take(),
                    common_event: frame.common_event,
                    entry_map: frame.entry_map,
                    event_scope: event.scope,
                    input: &input,
                    random: &mut random,
                    sounds: &mut self.sounds,
                    executed: &mut self.executed,
                    unsupported: &mut self.unsupported,
                    anomalies: &mut self.anomalies,
                    reported: &mut self.reported,
                    route_yielded: &mut self.route_yielded,
                    parallel: self.parallel,
                    yield_routes: self.yield_routes,
                    map_page: self.map_page,
                };
                note_command(&world.trace, self.trace_page, &cx);
                match run_command(&mut cx, event, world) {
                    Step::Ran(true) => {}
                    Step::Ran(false) => cx.report(),
                    Step::Next => continue,
                    Step::Yield(signal) => return signal,
                    Step::Ended(signal) => {
                        self.running = None;
                        return Some(signal);
                    }
                    Step::Loaded(signal) => {
                        self.purge();
                        return Some(signal);
                    }
                }
                if event.frames.len() == depth && event.frames.last().is_some_and(|f| f.pc <= at) {
                    record_backward_jump(&mut backward_jumps, &mut self.anomalies);
                }
            }
            if self.route_yielded {
                self.carried_input = Some(input.into_owned());
                return None;
            }
        }
        None
    }

    /// Lets go of the event whose last frame returned, keeping its frame list for the next.
    #[inline]
    fn complete_event(&mut self) -> InterpreterSignal {
        if let Some(ended) = self.running.take() {
            self.spare_frames = ended.frames;
        }
        InterpreterSignal::Completed
    }
}

/// Returns from the top frame of `event`, whose list ran out, with the parts of `world` a return
/// touches.
#[inline]
fn return_from_top_frame(event: &mut RunningEvent, world: &mut EventWorld) {
    let EventWorld {
        variables,
        common_selves,
        databases,
        party,
        trace,
        map_info,
        ..
    } = world;
    return_from_frame(
        event,
        variables,
        common_selves,
        databases,
        party,
        trace,
        map_info,
    );
}

/// `list` through `cache`, which takes another reference only when it holds a different list.
#[inline]
fn cached_list<'c>(
    cache: &'c mut Option<Arc<CommandList>>,
    list: &Arc<CommandList>,
) -> &'c Arc<CommandList> {
    if cache
        .as_ref()
        .is_some_and(|cached| !Arc::ptr_eq(cached, list))
    {
        *cache = None;
    }
    cache.get_or_insert_with(|| Arc::clone(list))
}

/// Counts a backward jump of this call, recording [`BehaviorAnomaly::TightPollingLoop`] once
/// when the count passes [`TIGHT_POLLING_JUMPS`].
#[inline]
fn record_backward_jump(jumps: &mut u32, anomalies: &mut AnomalyCounters) {
    *jumps = jumps.saturating_add(1);
    if *jumps == TIGHT_POLLING_JUMPS.saturating_add(1) {
        anomalies.record(BehaviorAnomaly::TightPollingLoop);
    }
}

/// Answers what the event waits on with `input`: a choice, a message, a key wait or a keyboard
/// input. A press that answers is spent (`input` loses its presses), and a message dismissed is
/// left in `dismissed`. `false` when the call ends here: nothing answered, or a key wait (whose
/// turn ends there, answered or not).
fn answer_waits(
    event: &mut RunningEvent,
    input: &mut Cow<'_, ControlInput>,
    world: &mut EventWorld,
    (sounds, parallel): (&mut Vec<SoundEffect>, bool),
    dismissed: &mut Option<ShownMessage>,
) -> bool {
    if event.choice.is_some() {
        if event.message_holds_choice_window() {
            return false;
        }
        // No typewriter runs in this call (the runner's tick does, in
        // `answer_prompt`), so there is nothing to wait for.
        let keys = (!world.choice_ignores_key_input).then_some(&world.key_permissions.key_input);
        let window = ChoiceWindow {
            keys,
            mouse: ChoiceMouse::of(&world.variables, keys, world.choice_hit.as_ref()),
            variables: &world.variables,
            databases: &world.databases,
            typewriter_gate: false,
        };
        let mut picked = None;
        let answered = event.answer_choice(input, &window, sounds, &mut picked);
        if let Some(picked) = picked {
            world.said.push(Said::Choice(picked));
        }
        if !answered {
            return false;
        }
        *input = Cow::Owned(input.without_presses());
    } else if event.message.is_some() {
        if !input.confirm() {
            return false;
        }
        *dismissed = event.message.take();
        *input = Cow::Owned(input.without_presses());
    } else if let Some(key) = event.key_wait {
        answer_key_wait(event, key, input, world, parallel);
        return false;
    } else if event.text_wait.is_some() {
        return answer_text_wait(event, world);
    }
    true
}

/// A key wait reads the keys at the event's turn, and the turn ends there, answered or not.
fn answer_key_wait(
    event: &mut RunningEvent,
    key: KeyInput,
    input: &ControlInput,
    world: &mut EventWorld,
    parallel: bool,
) {
    if key.reads_basic_keys() {
        world
            .basic_key_reads
            .record(parallel, BasicKeyRead::Waiting);
    }
    let code = key.wait_code_except(input, false, event.consumed_key);
    if code == 0 {
        return;
    }
    let Some(frame) = event.frames.last() else {
        return;
    };
    let cx = FrameAt::from((frame, event.scope));
    split_world!(world, cx => scope);
    scope.set_int(key.dest, code);
    event.key_wait = None;
    event.consumed_key = key.consumes(code).then_some(code);
}

/// A keyboard input: system string 68 mirrors the box each frame; once the input ends, the text
/// is stored and the event goes on this frame (`true`). `false` while it is typed.
fn answer_text_wait(event: &mut RunningEvent, world: &mut EventWorld) -> bool {
    world.variables.system_strings.insert(
        SYSTEM_STRING_KEYBOARD_INPUT,
        world.text_input.typed().to_owned(),
    );
    if std::mem::take(&mut world.simulated_enter) {
        world.text_input.simulate_enter();
    }
    let Some(answer) = world.text_input.take_answer() else {
        return false;
    };
    let Some(frame) = event.frames.last() else {
        return false;
    };
    let cx = FrameAt::from((frame, event.scope));
    let Some(wait) = event.text_wait.take() else {
        return false;
    };
    split_world!(world, cx => scope);
    let value = match answer {
        // `\x01` bytes are dropped from the typed text.
        TextInputAnswer::Entered(text) => wait.stored + &text.replace('\u{1}', ""),
        TextInputAnswer::Cancelled => wait.stored,
    };
    store_string_result(&mut scope, wait.dest, &value);
    true
}

/// The frame and event a scope is made for, outside a command's run.
struct FrameAt {
    common_event: Option<u32>,
    entry_map: Option<u32>,
    event_scope: EventScope,
}

impl From<(&Frame, EventScope)> for FrameAt {
    fn from((frame, event_scope): (&Frame, EventScope)) -> Self {
        Self {
            common_event: frame.common_event,
            entry_map: frame.entry_map,
            event_scope,
        }
    }
}

/// Whether command `opcode` only passes: the blank line (0), the comment (103) and the end of
/// a branch body (499). [`flow::step_flow_control`] runs them the same way when a trace is on.
const fn does_nothing(opcode: u32) -> bool {
    matches!(opcode, OPCODE_BLANK | OPCODE_COMMENT | OPCODE_BRANCH_END)
}

/// Where a command about to run is.
struct Position {
    scope: EventScope,
    common_event: Option<u32>,
    at: usize,
    opcode: u32,
    depth: usize,
}

/// Records where the command about to run is: in the crash context and in the `wolf_vm` log.
/// `executed` counts it.
fn note_position(executed: u64, position: &Position) {
    let Position {
        scope,
        common_event,
        at,
        opcode,
        depth,
    } = *position;
    crate::crash_context::record(
        scope.map_id,
        scope.event_id,
        common_event,
        at,
        opcode,
        depth,
    );
    log::trace!(
        target: "wolf_vm",
        "run={executed} map={} evt={} ce={common_event:?} line={at} op={opcode}",
        scope.map_id,
        scope.event_id,
    );
}

/// [`note_position`] for the command of `cx`, which the trace also takes when it is on.
fn note_command(trace: &TraceHandle, trace_page: u32, cx: &Cmd<'_>) {
    let (command, scope) = (cx.command, cx.event_scope);
    note_position(
        *cx.executed,
        &Position {
            scope,
            common_event: cx.common_event,
            at: cx.at,
            opcode: command.command_type,
            depth: cx.depth,
        },
    );
    if trace.is_on() {
        trace.command(&CommandTrace {
            event: scope.event_id,
            page: trace_page,
            common_event: cx.common_event,
            code: i32::try_from(command.command_type).unwrap_or(i32::MAX),
            ip: u32::try_from(cx.at).unwrap_or(u32::MAX),
            args: &command.int_args,
        });
    }
}

/// Runs one command through the step of its domain.
fn run_command(cx: &mut Cmd<'_>, event: &mut RunningEvent, world: &mut EventWorld) -> Step {
    match cx.command.command_type {
        OPCODE_MESSAGE
        | OPCODE_CHOICES
        | OPCODE_KEY_INPUT
        | OPCODE_KEY_PERMISSIONS
        | OPCODE_CLICK_MOVE => prompts::step_prompts_and_input(cx, event, world),
        OPCODE_CONDITION
        | OPCODE_STRING_CONDITION
        | OPCODE_VARIABLE
        | OPCODE_STRING
        | OPCODE_VARIABLE_PLUS
        | OPCODE_DATABASE
        | OPCODE_DB_QUERY
        | OPCODE_DB_DYNAMIC_ROW
        | OPCODE_DB_FILE_IO
        | OPCODE_DB_TEMP_EDIT
        | OPCODE_NETWORK
        | OPCODE_PARTY => variables::step_variables_and_db(cx, event, world),
        OPCODE_PICTURE
        | OPCODE_EFFECT
        | OPCODE_SCREEN_SHAKE
        | OPCODE_SCREEN_TONE
        | OPCODE_PREPARE_TRANSITION
        | OPCODE_EXECUTE_TRANSITION
        | OPCODE_TRANSITION
        | OPCODE_SCROLL_SCREEN => screen::step_pictures_and_effects(cx, event, world),
        OPCODE_SOUND => audio::step_audio(cx, world),
        OPCODE_TRANSFER
        | OPCODE_MOVE_ROUTE
        | OPCODE_WAIT_ROUTES
        | OPCODE_RESERVE_EVENT
        | OPCODE_EVENTS_MOVE_ON
        | OPCODE_EVENTS_MOVE_OFF
        | OPCODE_ERASE_EVENT
        | OPCODE_OVERWRITE_MAP_CHIPS
        | OPCODE_CHANGE_TILE_PASSABILITY
        | OPCODE_CHANGE_TILESET => world_events::step_world_and_events(cx, event, world),
        OPCODE_READ_SAVE
        | OPCODE_WRITE_SAVE
        | OPCODE_SAVE_LOAD
        | OPCODE_RETURN_TO_TITLE
        | OPCODE_END_GAME
        | OPCODE_STOP_NON_PIC
        | OPCODE_RESUME_NON_PIC
        | OPCODE_FORCE_CLOSE_MESSAGE
        | OPCODE_FORCE_CLOSE_CHOICE => system::step_system_and_save(cx, event, world),
        // Waits, calls, jumps, loops, branches, the commands that do nothing, and the
        // unsupported ones.
        _ => flow::step_flow_control(cx, event, world),
    }
}
