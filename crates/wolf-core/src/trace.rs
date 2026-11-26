//! Execution tracing: what the interpreter and the runner report to an observer.
//!
//! A [`TraceSink`] is told, tick by tick, which event commands ran ([`CommandTrace`]), which
//! variables they wrote ([`VarWriteTrace`]) and where the hero and the map events stand when the
//! tick ends ([`TickTrace`]). The engine holds the sink through a [`TraceHandle`]
//! ([`crate::EventWorld::trace`]); a headless runner turns what it receives into
//! `engine.trace.jsonl` (schema v1, `docs/public/reference/trace_schema.md`).
//!
//! The module is an observer and nothing else: it holds no state of the simulation, does no file
//! or clock access, and an event's outcome is the same with a sink attached or not. Everything a
//! sink is given is a primitive, a slice or a `str`, so the trait lists nothing that needs `std`.
//!
//! With no sink attached ([`TraceHandle::off`], the default) each hook is one `Option` check and
//! builds nothing: no operand list is copied, no old value is read.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

/// The table a recorded variable write went to. [`Self::name`] is the schema's `k`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceSpace {
    /// System variables (`sys`).
    System,
    /// The map event's self variables (`self`).
    SelfVar,
    /// The normal variables `V[n]` (`common`).
    Common,
    /// The common events' self variables (`cself`).
    CommonSelf,
    /// The user database (`udb`).
    UserDb,
    /// The variable database (`cdb`).
    VariableDb,
    /// The system database (`sdb`).
    SystemDb,
    /// The string variables (`str`).
    Text,
}

impl TraceSpace {
    /// The schema's key for the table.
    pub const fn name(self) -> &'static str {
        match self {
            Self::System => "sys",
            Self::SelfVar => "self",
            Self::Common => "common",
            Self::CommonSelf => "cself",
            Self::UserDb => "udb",
            Self::VariableDb => "cdb",
            Self::SystemDb => "sdb",
            Self::Text => "str",
        }
    }
}

/// Which entry of a [`TraceSpace`] was written. Its [`fmt::Display`] is the schema's `i`: the bare
/// number for a [`Self::Slot`], `owner:slot` for a [`Self::Owned`] slot and `type:data:field` for a
/// [`Self::Cell`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceIndex {
    /// Entry `n` of the table.
    Slot(u32),
    /// Slot `slot` of the variables another event or common event owns (a map event's ID, or a
    /// common event's ID).
    Owned {
        /// The owning map event's or common event's ID.
        owner: u32,
        /// The slot in the owner's variables.
        slot: u32,
    },
    /// A database cell: type, data (row) and field indices.
    Cell {
        /// The database type index.
        ty: u32,
        /// The data (row) index.
        data: u32,
        /// The field index.
        field: u32,
    },
}

impl fmt::Display for TraceIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Slot(n) => write!(f, "{n}"),
            Self::Owned { owner, slot } => write!(f, "{owner}:{slot}"),
            Self::Cell { ty, data, field } => write!(f, "{ty}:{data}:{field}"),
        }
    }
}

/// A value a variable held or was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceValue<'a> {
    /// A number.
    Int(i32),
    /// A string.
    Text(&'a str),
}

/// One event command, as the interpreter starts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandTrace<'a> {
    /// The map event running it (`NO_MAP_EVENT` for an autorun or parallel common event started
    /// by no map event).
    pub event: u32,
    /// The page of the map event it runs (0 for a common event).
    pub page: u32,
    /// The common event whose list the command belongs to; `None` in a map event's own list.
    pub common_event: Option<u32>,
    /// The command code.
    pub code: i32,
    /// The command's index in its list.
    pub ip: u32,
    /// The command's number operands as the list stores them: a variable reference stays a
    /// reference, it is not looked up.
    pub args: &'a [i32],
}

/// One variable write a command made, with the entry's value before and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VarWriteTrace<'a> {
    /// The table written.
    pub space: TraceSpace,
    /// The entry written.
    pub index: TraceIndex,
    /// The value before the write.
    pub old: TraceValue<'a>,
    /// The value after the write.
    pub new: TraceValue<'a>,
}

/// The state of one moving object (the hero or a map event) at the end of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectTrace {
    /// The map event's ID; `-1` for the hero.
    pub id: i32,
    /// The position in half tiles, horizontal.
    pub x: i32,
    /// The position in half tiles, vertical.
    pub y: i32,
    /// The facing as a numpad digit (`1..=9`).
    pub dir: u8,
    /// The sub-tile pixel offset, horizontal.
    pub vx: i32,
    /// The sub-tile pixel offset, vertical.
    pub vy: i32,
    /// Whether the object is shown: a page is active and it is not fully transparent.
    pub visible: bool,
}

/// What the interpreters wait for at the end of a tick.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WaitTrace {
    /// A message or a choice window is open.
    pub message: bool,
    /// A command 123 waits for a key.
    pub key: bool,
    /// The ticks left of a command 180 wait.
    pub timer: u32,
}

/// The state at the end of one update tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickTrace<'a> {
    /// The hero.
    pub hero: ObjectTrace,
    /// The map's events in map order.
    pub events: &'a [ObjectTrace],
    /// What the interpreters wait for.
    pub wait: WaitTrace,
}

/// An observer of the interpreter and the runner. Every method does nothing unless overridden.
///
/// A sink must not change the simulation: it is handed copies and borrows, and the engine does
/// not read anything back from it.
pub trait TraceSink {
    /// A command is about to run.
    fn command(&mut self, _command: &CommandTrace<'_>) {}

    /// A command wrote a variable. Called after the command's own [`Self::command`].
    fn var_write(&mut self, _write: &VarWriteTrace<'_>) {}

    /// The runner finished a tick (after every interpreter ran).
    fn tick(&mut self, _tick: &TickTrace<'_>) {}
}

/// The sink that sees everything and keeps nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoopTraceSink;

impl TraceSink for NoopTraceSink {}

/// The sink an [`crate::EventWorld`] reports to, if any. Cloning it shares the sink, so the code
/// that attached it keeps its own handle on what it collects. All handles compare equal and
/// print alike: a sink is no part of the simulation's state.
#[derive(Clone, Default)]
pub struct TraceHandle(Option<Rc<RefCell<dyn TraceSink>>>);

impl TraceHandle {
    /// No sink: every hook does nothing.
    pub const fn off() -> Self {
        Self(None)
    }

    /// A handle on `sink`.
    pub fn new(sink: Rc<RefCell<dyn TraceSink>>) -> Self {
        Self(Some(sink))
    }

    /// Whether a sink is attached; the hooks build nothing when it is not.
    pub const fn is_on(&self) -> bool {
        self.0.is_some()
    }

    /// Whether `self` and `other` report to the same sink (both off counts as not shared). A
    /// host that attached a sink can tell whether it is still the one in place before it
    /// detaches it.
    pub fn shares(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => std::ptr::addr_eq(Rc::as_ptr(a), Rc::as_ptr(b)),
            _ => false,
        }
    }

    /// Reports `command` to the sink.
    pub fn command(&self, command: &CommandTrace<'_>) {
        if let Some(sink) = &self.0 {
            sink.borrow_mut().command(command);
        }
    }

    /// Reports a variable write to the sink.
    pub fn var_write(&self, write: &VarWriteTrace<'_>) {
        if let Some(sink) = &self.0 {
            sink.borrow_mut().var_write(write);
        }
    }

    /// Reports the end of a tick to the sink.
    pub fn tick(&self, tick: &TickTrace<'_>) {
        if let Some(sink) = &self.0 {
            sink.borrow_mut().tick(tick);
        }
    }
}

impl fmt::Debug for TraceHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_on() {
            "TraceHandle(on)"
        } else {
            "TraceHandle(off)"
        })
    }
}

impl PartialEq for TraceHandle {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for TraceHandle {}

#[cfg(test)]
mod tests;
