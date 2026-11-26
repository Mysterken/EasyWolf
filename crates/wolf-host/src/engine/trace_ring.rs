//! The developer trace ring: the last [`TRACE_RING_CAPACITY`] commands and variable writes the
//! interpreters reported, one compact line each, for the diagnostic report.

use std::collections::VecDeque;
use std::fmt::Write as _;

use wolf_core::{CommandTrace, NO_MAP_EVENT, TraceSink, TraceValue, VarWriteTrace};

/// How many lines the ring keeps; the oldest goes when a new one comes.
pub const TRACE_RING_CAPACITY: usize = 200;
/// How many operands of a command a line lists before it elides the rest.
const MAX_ARGS: usize = 8;
/// How many characters of a string value a line keeps.
const MAX_TEXT: usize = 40;

/// A [`TraceSink`] that keeps the newest lines and nothing else. Ticks are not lines (an idle
/// game would fill the ring with them); the host stamps each line with its tick instead
/// ([`Self::set_tick`]).
#[derive(Debug, Default)]
pub struct TraceRingSink {
    lines: VecDeque<String>,
    tick: u64,
}

impl TraceRingSink {
    /// An empty ring.
    pub fn new() -> Self {
        Self::default()
    }

    /// The tick the next lines are stamped with.
    pub fn set_tick(&mut self, tick: u64) {
        self.tick = tick;
    }

    /// The lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }

    fn push(&mut self, line: String) {
        if self.lines.len() >= TRACE_RING_CAPACITY {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
}

fn value_text(value: &TraceValue<'_>) -> String {
    match value {
        TraceValue::Int(n) => n.to_string(),
        TraceValue::Text(text) => {
            let mut short: String = text.chars().take(MAX_TEXT).collect();
            if text.chars().count() > MAX_TEXT {
                short.push('…');
            }
            format!("\"{}\"", short.replace('\n', "\\n"))
        }
    }
}

impl TraceSink for TraceRingSink {
    fn command(&mut self, command: &CommandTrace<'_>) {
        let mut line = format!("t={} cmd ev=", self.tick);
        if command.event == NO_MAP_EVENT {
            line.push('-');
        } else {
            let _ = write!(line, "{}", command.event);
        }
        let _ = write!(line, " p={} ce=", command.page);
        match command.common_event {
            Some(id) => {
                let _ = write!(line, "{id}");
            }
            None => line.push('-'),
        }
        let shown = &command.args[..command.args.len().min(MAX_ARGS)];
        let _ = write!(
            line,
            " ip={} op={} args={shown:?}",
            command.ip, command.code
        );
        if command.args.len() > MAX_ARGS {
            let _ = write!(line, "+{}", command.args.len() - MAX_ARGS);
        }
        self.push(line);
    }

    fn var_write(&mut self, write: &VarWriteTrace<'_>) {
        let line = format!(
            "t={} var {}[{}] {} -> {}",
            self.tick,
            write.space.name(),
            write.index,
            value_text(&write.old),
            value_text(&write.new)
        );
        self.push(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolf_core::{TraceIndex, TraceSpace};

    #[test]
    fn the_ring_keeps_the_newest_200_commands_and_writes() {
        let mut ring = TraceRingSink::new();
        ring.set_tick(7);
        let args: Vec<i32> = (0..10).collect();
        for ip in 0..250 {
            ring.command(&CommandTrace {
                event: 3,
                page: 1,
                common_event: None,
                code: 121,
                ip,
                args: &args,
            });
        }
        ring.var_write(&VarWriteTrace {
            space: TraceSpace::Common,
            index: TraceIndex::Slot(5),
            old: TraceValue::Int(0),
            new: TraceValue::Int(9),
        });
        let lines = ring.lines();
        assert_eq!(lines.len(), TRACE_RING_CAPACITY);
        assert_eq!(
            lines[0],
            "t=7 cmd ev=3 p=1 ce=- ip=51 op=121 args=[0, 1, 2, 3, 4, 5, 6, 7]+2"
        );
        assert_eq!(lines[199], "t=7 var common[5] 0 -> 9");
    }

    #[test]
    fn a_common_event_without_a_map_event_and_a_string_write_read_compactly() {
        let mut ring = TraceRingSink::new();
        ring.command(&CommandTrace {
            event: NO_MAP_EVENT,
            page: 0,
            common_event: Some(12),
            code: 101,
            ip: 0,
            args: &[],
        });
        ring.var_write(&VarWriteTrace {
            space: TraceSpace::Text,
            index: TraceIndex::Slot(2),
            old: TraceValue::Text(""),
            new: TraceValue::Text("a\nb"),
        });
        assert_eq!(
            ring.lines(),
            [
                "t=0 cmd ev=- p=0 ce=12 ip=0 op=101 args=[]",
                "t=0 var str[2] \"\" -> \"a\\nb\""
            ]
        );
    }
}
