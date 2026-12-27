//! The savestate codec of the interpreters ([`crate::savestate`]): their running events, call
//! stacks and prompts. A frame is saved as its [`FrameSource`] and place, and its commands are
//! bound again from the game's data on a restore.

use super::*;
use crate::savestate::codec::{Persist, Reader, Writer, persist_struct};
use crate::savestate::{ENTRY_MAP_STATE_VERSION, StateError};

persist_struct!(OpenLoop {
    opener,
    end,
    remaining
});
persist_struct!(TextWait { dest, stored });
persist_struct!(ChoicePrompt {
    options,
    colors,
    images,
    cursor,
    cancel,
    cases,
    at
} skip {
    styles,
    opening
});
persist_struct!(RunningEvent {
    scope,
    frames,
    message,
    closed,
    choice,
    wait,
    key_wait,
    consumed_key,
    route_wait,
    all_routes_wait,
    text_wait,
    scroll_wait
});
// The reports of unsupported commands go to the host as they happen, and the spare frames are a
// pool: neither is state the next tick reads.
persist_struct!(EventInterpreter {
    running,
    sounds,
    anomalies,
    executed,
    parallel,
    map_page,
    trace_page,
    yield_routes,
    route_yielded,
    carried_input
} skip {
    unsupported,
    reported,
    spare_frames
});

impl EventInterpreter {
    /// The command list the run started with (its first frame's), while one runs.
    pub(crate) fn root_commands(&self) -> Option<&Arc<CommandList>> {
        Some(&self.running.as_ref()?.frames.first()?.commands)
    }
}

impl Persist for FrameSource {
    fn save(&self, w: &mut Writer) {
        match *self {
            Self::CommonEvent(id) => {
                w.u8(0);
                w.u32(id);
            }
            Self::MapEvent {
                map_id,
                event_id,
                page_index,
            } => {
                w.u8(1);
                w.u32(map_id);
                w.u32(event_id);
                page_index.save(w);
            }
            Self::Synthetic => w.u8(2),
        }
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        match r.u8()? {
            0 => Ok(Self::CommonEvent(r.u32()?)),
            1 => Ok(Self::MapEvent {
                map_id: r.u32()?,
                event_id: r.u32()?,
                page_index: usize::load(r)?,
            }),
            2 => Ok(Self::Synthetic),
            _ => Err(StateError::Corrupt("unknown frame source")),
        }
    }
}

impl Persist for Frame {
    fn save(&self, w: &mut Writer) {
        // The commands are named by the source; the jump cache is rebuilt as the frame runs.
        let Self {
            source,
            commands: _,
            pc,
            loops,
            returns,
            common_event,
            entry_map,
            outer_event_id,
            jumps: _,
        } = self;
        source.save(w);
        pc.save(w);
        loops.save(w);
        returns.save(w);
        common_event.save(w);
        outer_event_id.save(w);
        entry_map.save(w);
    }

    fn load(r: &mut Reader<'_>) -> Result<Self, StateError> {
        let source = FrameSource::load(r)?;
        let pc = usize::load(r)?;
        let loops = Vec::<OpenLoop>::load(r)?;
        let returns = Option::<(usize, i32)>::load(r)?;
        let common_event = Option::<u32>::load(r)?;
        let outer_event_id = Option::<u32>::load(r)?;
        let entry_map = if r.version() >= ENTRY_MAP_STATE_VERSION {
            Option::<u32>::load(r)?
        } else {
            // A version 1 state kept none: a map event's own map is in its source, and its
            // common events resolved on the map shown.
            match source {
                FrameSource::MapEvent { map_id, .. } => Some(map_id),
                FrameSource::CommonEvent(_) | FrameSource::Synthetic => None,
            }
        };
        let commands = r.resolve(source)?;
        let len = commands.len();
        let in_list = |index: usize| index <= len;
        if !in_list(pc)
            || loops
                .iter()
                .any(|open| !in_list(open.opener) || !in_list(open.end))
        {
            return Err(StateError::Corrupt(
                "a frame's place is past its commands (the game's data changed)",
            ));
        }
        Ok(Self {
            source,
            commands,
            pc,
            loops,
            returns,
            common_event,
            entry_map,
            outer_event_id,
            jumps: JumpCache::default(),
        })
    }
}
