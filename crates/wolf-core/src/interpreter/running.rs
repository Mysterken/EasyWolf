//! The state of a running event: its frames, the open loops, the choice window and its
//! mouse state, and what holds the interpreter between calls.

use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct RunningEvent {
    pub(super) scope: EventScope,
    /// The map event's (or triggered common event's) frame, then one per
    /// common event called.
    pub(super) frames: Vec<Frame>,
    /// The message shown, waiting for confirm (or kept above a choice prompt).
    pub(super) message: Option<ShownMessage>,
    /// A message [`EventInterpreter::answer_prompt`] closed, kept for a
    /// choice prompt that follows it.
    pub(super) closed: Option<ShownMessage>,
    pub(super) choice: Option<ChoicePrompt>,
    /// Ticks left of a command 180 wait.
    pub(super) wait: u32,
    /// A command 123 waiting for a key.
    pub(super) key_wait: Option<KeyInput>,
    /// The code the last command 123 wait answered with, while that key
    /// stays down: a wait does not answer with it again until it is
    /// released.
    pub(super) consumed_key: Option<i32>,
    /// A command 201 waiting for this character's forced route to end.
    pub(super) route_wait: Option<RouteTarget>,
    /// A command 202 waiting for every forced route to end.
    pub(super) all_routes_wait: bool,
    /// A command 122 waiting for its keyboard input.
    pub(super) text_wait: Option<TextWait>,
    /// A command 281 waiting for its scroll to stop.
    pub(super) scroll_wait: bool,
}

impl RunningEvent {
    /// The checks before each command: a
    /// command 180 wait counts down and ends the turn, and a transition with "(Wait)", a 201
    /// route wait or a 202 wait for every route holds the event. True when
    /// the event's turn ends here.
    ///
    /// This runs before every command, so each part of the world is read only
    /// for the hold that needs it.
    pub(super) fn is_held(&mut self, world: &EventWorld) -> bool {
        // A transition with "(Wait)" holds every interpreter, whatever its event
        // waits for.
        if world.screen_transition.holds_events(&world.transition) {
            return true;
        }
        if let Some(target) = self.route_wait {
            let pending = world.move_routes.iter().any(|m| m.target == target);
            if pending || world.routes_running.contains(&target) {
                return true;
            }
            self.route_wait = None;
        }
        // Game.exe checks the hero, the followers and every map event for a
        // forced route.
        if self.all_routes_wait {
            if !world.move_routes.is_empty() || !world.routes_running.is_empty() {
                return true;
            }
            self.all_routes_wait = false;
        }
        // A command 281 with "(Wait)" holds until the scroll stops.
        if self.scroll_wait {
            if world.screen_scroll.is_moving() {
                return true;
            }
            self.scroll_wait = false;
        }
        // A command 180 wait counts down by the frame step, and the turn ends.
        if self.wait > 0 {
            self.wait = self.wait.saturating_sub(world.frame_step.max(1));
            return true;
        }
        false
    }

    /// The message above the choices keeps their window closed: until it is all shown, and at
    /// every `\!`, one that ends it included.
    pub(super) fn message_holds_choice_window(&self) -> bool {
        self.message
            .as_ref()
            .is_some_and(|message| !message.is_complete() || message.awaits_confirm())
    }

    /// The message above the choices is not all shown yet.
    pub(super) fn message_above_unfinished(&self) -> bool {
        self.message
            .as_ref()
            .is_some_and(|message| !message.is_complete())
    }

    /// The choice window's frame on the open prompt ([`answer_choice`]):
    /// its sounds join `sounds`, and an answer closes the prompt and the
    /// message above it and jumps to the branch picked. True if answered.
    pub(super) fn answer_choice(
        &mut self,
        input: &ControlInput,
        window: &ChoiceWindow<'_>,
        sounds: &mut Vec<SoundEffect>,
        picked: &mut Option<String>,
    ) -> bool {
        // The window reads no keys until the message above it is all shown.
        if window.typewriter_gate && self.message_above_unfinished() {
            return false;
        }
        let Some(prompt) = &mut self.choice else {
            return false;
        };
        if prompt.opening > 0 {
            return false;
        }
        let filtered;
        let input = match window.keys {
            Some(keys) => {
                filtered = keys.filter_control(input);
                &filtered
            }
            None => input,
        };
        let mouse = window
            .mouse
            .as_ref()
            .map(|rules| rules.frame(prompt.options.len(), input));
        let mut played = Vec::new();
        let target = answer_choice(prompt, input, mouse, &mut played);
        // A cancel is not something the player said.
        if played.contains(&SYSTEM_CHOICE_CONFIRM_SE) && !played.contains(&SYSTEM_CHOICE_CANCEL_SE)
        {
            picked.clone_from(&prompt.options.get(prompt.cursor).cloned());
        }
        sounds.extend(played.into_iter().filter_map(|n| window.sound(n)));
        let Some(target) = target else {
            return false;
        };
        let at = prompt.at;
        self.choice = None;
        self.message = None;
        if let Some(frame) = self.frames.last_mut() {
            frame.pc = jump_to_case(&frame.commands, at, Some(target));
        }
        true
    }
}

/// What the choice window reads besides the keys.
pub(super) struct ChoiceWindow<'a> {
    /// The keys command 126 lets through for key input, from version 3.63
    /// ([`crate::system_info::CHOICE_KEY_INPUT_VERSION`]); `None` lets
    /// every key through.
    pub(super) keys: Option<&'a KeyMask>,
    /// The mouse, when system variable 73 lets the window read it.
    pub(super) mouse: Option<ChoiceMouse<'a>>,
    /// For system variables 17..=19, the rows of its sounds.
    pub(super) variables: &'a VariableStore,
    pub(super) databases: &'a Databases,
    /// Whether the message above the window must be all shown first. Only
    /// the frame that runs the message's typewriter ([`ChoiceWindow::of`],
    /// [`RunningEvent::answer_prompt`]) can wait for it.
    pub(super) typewriter_gate: bool,
}

impl<'a> ChoiceWindow<'a> {
    /// The window's own frame, after the message above it ran.
    pub(super) fn of(world: &'a EventWorld) -> Self {
        Self {
            keys: (!world.choice_ignores_key_input).then_some(&world.key_permissions.key_input),
            mouse: ChoiceMouse::of(
                &world.variables,
                (!world.choice_ignores_key_input).then_some(&world.key_permissions.key_input),
                world.choice_hit.as_ref(),
            ),
            variables: &world.variables,
            databases: &world.databases,
            typewriter_gate: true,
        }
    }

    /// The sound system variable `n` names: a row of the sound effect list
    /// when 0 or more (`test edi, edi; js`) whose file is not
    /// empty, played centered on channel -1.
    pub(super) fn sound(&self, n: u32) -> Option<SoundEffect> {
        let row = self.variables.system_var(n);
        if row < 0 {
            return None;
        }
        let (file, volume, pitch) = list_entry(self.databases, SE_LIST_TYPE, row)?;
        (!file.is_empty()).then(|| SoundEffect {
            channel: -1,
            ..SoundEffect::from_percents(file, volume, pitch, 0.0)
        })
    }
}

/// How the choice window reads the mouse while system variable 73 is 1.
pub(super) struct ChoiceMouse<'a> {
    /// The rows as the host drew them; none, no row can be hovered.
    pub(super) layout: Option<&'a ChoiceHitLayout>,
    pub(super) settings: ChoiceHitSettings,
    /// The clicks count: from version 3.63 command 126's "Key Input" table
    /// lets the mouse through; below it, always.
    pub(super) clicks: bool,
}

impl<'a> ChoiceMouse<'a> {
    /// The mouse rules, or `None` while system variable 73 is not 1. `keys`
    /// is the "Key Input" table, `None` below version 3.63.
    pub(super) fn of(
        variables: &VariableStore,
        keys: Option<&KeyMask>,
        layout: Option<&'a ChoiceHitLayout>,
    ) -> Option<Self> {
        (variables.system_var(SYSTEM_ALLOW_MOUSE_ON_WINDOWS) == 1).then(|| Self {
            layout,
            settings: ChoiceHitSettings::of(variables),
            clicks: keys.is_none_or(|keys| keys.mouse),
        })
    }

    /// What the mouse does to a prompt of `options` rows this frame.
    pub(super) fn frame(&self, options: usize, input: &ControlInput) -> MouseFrame {
        let mouse = input.held.mouse;
        MouseFrame {
            hover: self
                .layout
                .and_then(|layout| layout.option_at((mouse.x, mouse.y), self.settings))
                .filter(|&option| option < options),
            left: self.clicks && input.pressed.mouse.left,
            right: self.clicks && input.pressed.mouse.right,
        }
    }
}

/// The mouse's part of one choice window frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MouseFrame {
    /// The option under the pointer.
    pub(super) hover: Option<usize>,
    /// A left / right click pressed this frame that counts.
    pub(super) left: bool,
    pub(super) right: bool,
}

/// A command 122 keyboard input under way: the
/// variable the text goes to and what the command stored
/// there, which the text is appended to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TextWait {
    pub(super) dest: i32,
    pub(super) stored: String,
}

/// Where the commands of an interpreter frame come from, so a savestate can name them instead of
/// copying them ([`crate::savestate`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameSource {
    /// Common event `id`'s commands.
    CommonEvent(u32),
    /// The commands of page `page_index` of event `event_id` on map `map_id`.
    MapEvent {
        /// The map whose event it is.
        map_id: u32,
        /// The event's ID.
        event_id: u32,
        /// The page's index among the event's pages.
        page_index: usize,
    },
    /// A command list built by the caller, not read from the game's data (tests and tools that
    /// start raw command lists); a restore asks its resolver for it like any other.
    Synthetic,
}

impl FrameSource {
    /// The common event the frame runs, whose common self variables it uses.
    pub const fn common_event(self) -> Option<u32> {
        match self {
            Self::CommonEvent(id) => Some(id),
            Self::MapEvent { .. } | Self::Synthetic => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Frame {
    /// Where [`Self::commands`] come from.
    pub(super) source: FrameSource,
    pub(super) commands: Arc<CommandList>,
    /// Next command to run.
    pub(super) pc: usize,
    /// Open loops, innermost last.
    pub(super) loops: Vec<OpenLoop>,
    /// `(C[index], destination)`: the value handed to the caller on return.
    pub(super) returns: Option<(usize, i32)>,
    /// The common event this frame runs, whose common self variables it
    /// uses; `None` for the map event.
    pub(super) common_event: Option<u32>,
    /// The map shown when the frame was entered, whose map event self variables it may use
    /// ([`crate::map_info::MapInfo::frame_scope`]); `None` for a list started by hand.
    pub(super) entry_map: Option<u32>,
    /// The map event ID the caller ran under when this frame is a called
    /// map event's page; restored when the frame returns.
    pub(super) outer_event_id: Option<u32>,
    /// The 213 jumps of `commands` already resolved.
    pub(super) jumps: JumpCache,
}

impl Frame {
    pub(super) fn new(commands: Arc<CommandList>, source: FrameSource) -> Self {
        Self {
            source,
            commands,
            pc: 0,
            loops: Vec::new(),
            returns: None,
            common_event: source.common_event(),
            entry_map: match source {
                FrameSource::MapEvent { map_id, .. } => Some(map_id),
                FrameSource::CommonEvent(_) | FrameSource::Synthetic => None,
            },
            outer_event_id: None,
            jumps: JumpCache::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpenLoop {
    /// Index of the `170` / `179`.
    pub(super) opener: usize,
    /// Index of the `498`.
    pub(super) end: usize,
    /// Passes left for a counted loop.
    pub(super) remaining: Option<i32>,
}

/// Where a branch continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CaseTarget {
    Case(i32),
    Else,
    Cancel,
}
