//! The long recording of a bug bundle: the save the game was loaded from (or a new game), a
//! savestate of its first tick, and every input since, so a bug can be replayed from a start that
//! a player, and a save file, can reach.
//!
//! A [`Segment`] begins at a load or a new game (a boot, or a return to the title). The one before
//! it is kept too, while the two together are inside the limit, so a bug that only shows after a
//! return to the title can be replayed across it.

use std::fmt::Write as _;
use std::mem::size_of;

use wolf_core::InputSnapshot;

use super::{json_string, save_file_base_name};
use crate::engine::input_ring::{key_lines, mouse_lines};
use crate::text_entry::EntryKey;

/// The most ticks a recording keeps from a start: ten minutes at 60 ticks a second.
pub const START_RECORDING_MAX_TICKS: u64 = 36_000;
/// The most memory the recorded input of a start may take.
pub const START_RECORDING_MAX_BYTES: usize = 8 * 1024 * 1024;

/// Something done to the game from outside its keys and pointer, which a replay does again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartAction {
    /// The player's F12: back to the title ([`crate::EngineHost::soft_reset`]).
    SoftReset,
    /// The front end's own return to the title ([`crate::EngineHost::return_to_title`]).
    Title,
    /// The game restarted itself (command 1000). A replay restarts by itself.
    Restart,
    /// A key or typed text for the open input box.
    Text(EntryKey),
    /// A tap or a drag put a choice window's cursor on this row.
    Choice(usize),
}

impl StartAction {
    /// The action as the fields of its `start_input.jsonl` line, after `tick`.
    fn fields(&self) -> String {
        match self {
            Self::SoftReset => "\"action\": \"f12\"".to_owned(),
            Self::Title => "\"action\": \"title\"".to_owned(),
            Self::Restart => "\"action\": \"restart\"".to_owned(),
            Self::Choice(row) => format!("\"action\": \"choice\", \"row\": {row}"),
            Self::Text(key) => {
                let (name, text) = text_key_fields(key);
                let mut out = format!("\"action\": \"text\", \"key\": \"{name}\"");
                if let Some(text) = text {
                    let _ = write!(out, ", \"text\": {}", json_string(text));
                }
                out
            }
        }
    }

    /// The action a `start_input.jsonl` line names with its `action`, `key`, `text` and `row`
    /// fields; `None` for one this build does not know.
    pub fn from_fields(
        action: &str,
        key: Option<&str>,
        text: Option<&str>,
        row: Option<u64>,
    ) -> Option<Self> {
        Some(match action {
            "f12" => Self::SoftReset,
            "title" => Self::Title,
            "restart" => Self::Restart,
            "choice" => Self::Choice(usize::try_from(row?).ok()?),
            "text" => Self::Text(match key? {
                "text" => EntryKey::Text(text?.to_owned()),
                "backspace" => EntryKey::Backspace,
                "delete" => EntryKey::Delete,
                "left" => EntryKey::Left,
                "right" => EntryKey::Right,
                "home" => EntryKey::Home,
                "end" => EntryKey::End,
                "submit" => EntryKey::Submit,
                "cancel" => EntryKey::Cancel,
                _ => return None,
            }),
            _ => return None,
        })
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Text(EntryKey::Text(text)) => size_of::<(u64, Self)>() + text.len(),
            _ => size_of::<(u64, Self)>(),
        }
    }
}

fn text_key_fields(key: &EntryKey) -> (&'static str, Option<&str>) {
    match key {
        EntryKey::Text(text) => ("text", Some(text)),
        EntryKey::Backspace => ("backspace", None),
        EntryKey::Delete => ("delete", None),
        EntryKey::Left => ("left", None),
        EntryKey::Right => ("right", None),
        EntryKey::Home => ("home", None),
        EntryKey::End => ("end", None),
        EntryKey::Submit => ("submit", None),
        EntryKey::Cancel => ("cancel", None),
    }
}

/// What a segment began with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Origin {
    /// A load: the files it read, as they were then.
    Save(Vec<(String, Vec<u8>)>),
    /// The developer's "Start a test here": the files of the save it made in memory.
    Test(Vec<(String, Vec<u8>)>),
    /// A new game: the boot, or a return to the title.
    NewGame { from_title: bool },
    /// The player went back to a saved moment, with these save files.
    Moment(Vec<(String, Vec<u8>)>),
}

impl Origin {
    /// The save files the start was loaded from.
    pub(super) fn files(&self) -> Option<&[(String, Vec<u8>)]> {
        match self {
            Self::Save(files) | Self::Test(files) | Self::Moment(files) => Some(files),
            Self::NewGame { .. } => None,
        }
    }
}

/// One start and what was done since.
#[derive(Debug, Clone)]
pub(super) struct Segment {
    pub(super) origin: Origin,
    /// The deflated savestate of the first tick.
    pub(super) state: Vec<u8>,
    /// The tick of [`Self::state`].
    pub(super) tick: u64,
    /// The ticks recorded.
    pub(super) ticks: u64,
    /// The input of the ticks whose input differs from the one before, numbered from the start.
    entries: Vec<(u64, InputSnapshot)>,
    actions: Vec<(u64, StartAction)>,
    bytes: usize,
    /// The input holds everything done since the start: false once a limit was passed.
    pub(super) complete: bool,
}

impl Segment {
    fn new(origin: Origin, state: Vec<u8>, tick: u64) -> Self {
        Self {
            origin,
            state,
            tick,
            ticks: 0,
            entries: Vec::new(),
            actions: Vec::new(),
            bytes: 0,
            complete: true,
        }
    }

    /// The name of the save file the segment was loaded from.
    pub(super) fn save_name(&self) -> Option<&str> {
        let (name, _) = self.origin.files()?.first()?;
        Some(save_file_base_name(name))
    }

    /// Drops the long input: the save and the first state stay.
    fn give_up(&mut self) {
        self.complete = false;
        self.entries = Vec::new();
        self.actions = Vec::new();
        self.bytes = 0;
    }

    fn check_limits(&mut self, limits: Limits) {
        if self.complete && (self.ticks > limits.ticks || self.bytes > limits.bytes) {
            self.give_up();
        }
    }

    fn push_input(&mut self, input: &InputSnapshot, limits: Limits) {
        if self.complete {
            let changed = self.entries.last().is_none_or(|(_, last)| last != input);
            if changed || input.mouse.wheel != 0 {
                self.entries.push((self.ticks, *input));
                self.bytes += size_of::<(u64, InputSnapshot)>();
            }
        }
        self.ticks += 1;
        self.check_limits(limits);
    }

    fn push_action(&mut self, action: StartAction, limits: Limits) {
        if self.complete {
            self.bytes += action.bytes();
            self.actions.push((self.ticks, action));
            self.check_limits(limits);
        }
    }

    /// Adds `next`, which began where this segment ends.
    fn append(&mut self, next: Self, limits: Limits) {
        let base = self.ticks;
        self.ticks += next.ticks;
        if !next.complete {
            self.give_up();
        }
        if self.complete {
            self.bytes += next.bytes;
            self.entries
                .extend(next.entries.into_iter().map(|(t, i)| (t + base, i)));
            self.actions
                .extend(next.actions.into_iter().map(|(t, a)| (t + base, a)));
        }
        self.check_limits(limits);
    }

    /// `start_input.jsonl`: the keys as `recent_input.jsonl` writes them, and the actions, each
    /// before the keys of its tick.
    pub(super) fn input_jsonl(&self) -> String {
        let keys = key_lines(self.entries.iter().map(|(tick, input)| (*tick, input)));
        let mut lines: Vec<(u64, u8, String)> = self
            .actions
            .iter()
            .map(|(tick, action)| {
                let line = format!("{{\"tick\": {tick}, {}}}", action.fields());
                (*tick, 0, line)
            })
            .collect();
        lines.extend(keys.lines().filter_map(|line| {
            let tick = line
                .strip_prefix("{\"tick\": ")?
                .split(',')
                .next()?
                .parse()
                .ok()?;
            Some((tick, 1, line.to_owned()))
        }));
        lines.sort_by_key(|&(tick, kind, _)| (tick, kind));
        lines
            .iter()
            .map(|(_, _, line)| format!("{line}\n"))
            .collect()
    }

    /// `start_mouse.jsonl`.
    pub(super) fn mouse_jsonl(&self) -> String {
        mouse_lines(self.entries.iter().map(|(tick, input)| (*tick, input)))
    }
}

/// How long and how large a segment may grow.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub(super) ticks: u64,
    pub(super) bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            ticks: START_RECORDING_MAX_TICKS,
            bytes: START_RECORDING_MAX_BYTES,
        }
    }
}

/// The segments recorded.
#[derive(Debug, Default)]
pub(super) struct StartRecording {
    /// The latest start; `None` while it is not known.
    pub(super) current: Option<Segment>,
    /// The one before it.
    pub(super) previous: Option<Segment>,
    /// A start that begins with the next tick that runs.
    pending: Option<Origin>,
    pub(super) limits: Limits,
}

impl StartRecording {
    /// A start whose first tick is the next to run.
    pub(super) fn begin_next_tick(&mut self, origin: Origin) {
        self.pending = Some(origin);
    }

    /// The pending load is the developer's own.
    pub(super) fn mark_pending_test(&mut self) {
        if let Some(Origin::Save(files)) = &mut self.pending {
            self.pending = Some(Origin::Test(std::mem::take(files)));
        }
    }

    /// A start is waiting for its first state.
    pub(super) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Forgets every start: the game was put back to a moment this recording did not see.
    pub(super) fn forget(&mut self) {
        self.current = None;
        self.previous = None;
        self.pending = None;
    }

    /// Begins the pending start with `state`, the deflated savestate of tick `tick`.
    pub(super) fn begin(&mut self, state: Vec<u8>, tick: u64) {
        let Some(origin) = self.pending.take() else {
            return;
        };
        let next = Segment::new(origin, state, tick);
        // No input led to the key's save, so the start before it replays nowhere: it goes.
        if matches!(next.origin, Origin::Test(_)) {
            self.current = None;
            self.previous = None;
        }
        if let Some(current) = self.current.take() {
            // A load on a title that a return brought up: the title was not a game of its own,
            // so its ticks go on the start before it.
            let title_only = current.origin == Origin::NewGame { from_title: true }
                && matches!(next.origin, Origin::Save(_));
            match &mut self.previous {
                Some(previous) if title_only => previous.append(current, self.limits),
                _ => self.previous = Some(current),
            }
        }
        self.current = Some(next);
        self.trim_previous();
    }

    /// Records the input of the tick about to run.
    pub(super) fn record_input(&mut self, input: &InputSnapshot) {
        if let Some(current) = &mut self.current {
            current.push_input(input, self.limits);
            self.trim_previous();
        }
    }

    /// Records `action`, done before the next tick.
    pub(super) fn record_action(&mut self, action: StartAction) {
        if let Some(current) = &mut self.current {
            current.push_action(action, self.limits);
        }
    }

    /// Lets the earlier start go once it is past the limit with the latest one.
    fn trim_previous(&mut self) {
        let latest = self.current.as_ref().map_or(0, |current| current.ticks);
        if self.previous.as_ref().is_some_and(|previous| {
            !previous.complete || previous.ticks + latest > self.limits.ticks
        }) {
            self.previous = None;
        }
    }
}
