//! Where the event VM last was, kept for a crash report.
//!
//! The interpreter notes the command it is about to run ([`record`]) and the host reads the
//! note back ([`last_position`]) when a panic needs explaining. Nothing here decides anything:
//! it is a write-only trail of five numbers, held in atomics so that a panic hook on any thread
//! can read it without a lock the panicking thread might already hold.
//!
//! The position is the last command the VM *started*. It is not cleared when an event ends, so
//! a crash after the VM went idle names the last command that ran; the report says "last".

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Stored in place of "no common event": the position is in a map event.
const NO_COMMON_EVENT: u32 = u32::MAX;
/// Stored in place of "no map": no map has been entered yet.
const NO_MAP: u32 = u32::MAX;

static ACTIVE_MAP: AtomicU32 = AtomicU32::new(NO_MAP);
static COMMANDS_RUN: AtomicU64 = AtomicU64::new(0);
static MAP_ID: AtomicU32 = AtomicU32::new(0);
static EVENT_ID: AtomicU32 = AtomicU32::new(0);
static COMMON_EVENT: AtomicU32 = AtomicU32::new(NO_COMMON_EVENT);
static LINE: AtomicU32 = AtomicU32::new(0);
static OPCODE: AtomicU32 = AtomicU32::new(0);
static DEPTH: AtomicU32 = AtomicU32::new(0);

/// A command the VM started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmPosition {
    /// The map the running event belongs to.
    pub map_id: u32,
    /// The map event that is running, or that called the common event.
    pub event_id: u32,
    /// The common event the command is in, when it is not in the map event itself.
    pub common_event: Option<u32>,
    /// The command's index in its event's command list.
    pub line: u32,
    /// The command's opcode.
    pub opcode: u32,
    /// How many events are nested at this point (1 for the event itself).
    pub depth: u32,
    /// Commands the VM has started since the process began.
    pub commands_run: u64,
}

/// Notes the map the player is on, which the host sets whenever it steps the game.
pub fn set_active_map(map_id: u32) {
    ACTIVE_MAP.store(map_id, Ordering::Relaxed);
}

/// The map the player is on; `None` before the host has set one.
pub fn active_map() -> Option<u32> {
    let map_id = ACTIVE_MAP.load(Ordering::Relaxed);
    (map_id != NO_MAP).then_some(map_id)
}

/// Notes the command the VM is about to run.
///
/// It runs for every command, so the count is a load and a store, not an atomic
/// read-modify-write (a locked instruction): the VM runs on one thread, its only writer. VMs on
/// several threads at once (parallel tests) may lose counts, which only a crash report reads.
pub fn record(
    map_id: u32,
    event_id: u32,
    common_event: Option<u32>,
    line: usize,
    opcode: u32,
    depth: usize,
) {
    MAP_ID.store(map_id, Ordering::Relaxed);
    EVENT_ID.store(event_id, Ordering::Relaxed);
    COMMON_EVENT.store(common_event.unwrap_or(NO_COMMON_EVENT), Ordering::Relaxed);
    LINE.store(u32::try_from(line).unwrap_or(u32::MAX), Ordering::Relaxed);
    OPCODE.store(opcode, Ordering::Relaxed);
    DEPTH.store(u32::try_from(depth).unwrap_or(u32::MAX), Ordering::Relaxed);
    let commands_run = COMMANDS_RUN.load(Ordering::Relaxed).wrapping_add(1);
    COMMANDS_RUN.store(commands_run, Ordering::Relaxed);
}

/// The last command the VM started; `None` before it has started any.
///
/// The fields are read one by one, so a read that races a [`record`] on another thread can mix
/// two neighbouring commands. For a crash report that is good enough.
pub fn last_position() -> Option<VmPosition> {
    let commands_run = COMMANDS_RUN.load(Ordering::Relaxed);
    if commands_run == 0 {
        return None;
    }
    let common_event = COMMON_EVENT.load(Ordering::Relaxed);
    Some(VmPosition {
        map_id: MAP_ID.load(Ordering::Relaxed),
        event_id: EVENT_ID.load(Ordering::Relaxed),
        common_event: (common_event != NO_COMMON_EVENT).then_some(common_event),
        line: LINE.load(Ordering::Relaxed),
        opcode: OPCODE.load(Ordering::Relaxed),
        depth: DEPTH.load(Ordering::Relaxed),
        commands_run,
    })
}
