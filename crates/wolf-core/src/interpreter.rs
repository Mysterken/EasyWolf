//! Minimal event command interpreter: messages (101) and map transfers (130).
//!
//! Only commands at branch depth 0 run. Branch commands (conditions 111,
//! choices 102) need the variable tables and are not implemented, so the
//! commands nested in their cases (depth >= 1) are skipped along with them.
//! Every other top-level opcode is skipped too.

use wolf_parsers::EventCommand;

use crate::message::display_text;

/// Command 101: show a message, then wait for confirm.
pub const OPCODE_MESSAGE: u32 = 101;
/// Command 130: transfer a character to a map position.
pub const OPCODE_TRANSFER: u32 = 130;
/// Transfer target meaning the hero (the player).
pub const TRANSFER_TARGET_HERO: i32 = -1;

/// What the interpreter needs from its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterpreterSignal {
    /// A message is shown ([`EventInterpreter::message`]) until confirm.
    ShowMessage(String),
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
    event_id: u32,
    commands: Vec<EventCommand>,
    /// Next command to run.
    pc: usize,
    /// The message shown while waiting for confirm.
    message: Option<String>,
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
        self.running.as_ref().map(|event| event.event_id)
    }

    /// The message waiting for confirm, if any.
    pub fn message(&self) -> Option<&str> {
        self.running.as_ref()?.message.as_deref()
    }

    /// Starts `commands` (a copy is kept, so the map may change while it
    /// runs), replacing any running event. Nothing runs until [`Self::resume`].
    pub fn start(&mut self, event_id: u32, commands: &[EventCommand]) {
        self.running = Some(RunningEvent {
            event_id,
            commands: commands.to_vec(),
            pc: 0,
            message: None,
        });
    }

    /// Runs commands until one needs the host: a message (shown until a later
    /// call with `confirm`), a transfer, or the end of the list. While a
    /// message waits, calls without `confirm` return `None`, as do calls when
    /// no event is running.
    pub fn resume(&mut self, confirm: bool) -> Option<InterpreterSignal> {
        let event = self.running.as_mut()?;
        if event.message.is_some() {
            if !confirm {
                return None;
            }
            event.message = None;
        }
        while let Some(command) = event.commands.get(event.pc) {
            event.pc += 1;
            if command.branch_depth != 0 {
                continue;
            }
            match command.command_type {
                OPCODE_MESSAGE => {
                    let raw = command.str_args.first().map_or("", |s| s.as_str());
                    let text = display_text(raw);
                    event.message = Some(text.clone());
                    return Some(InterpreterSignal::ShowMessage(text));
                }
                OPCODE_TRANSFER => {
                    if let Some(signal) = transfer_signal(command) {
                        return Some(signal);
                    }
                }
                _ => {}
            }
        }
        self.running = None;
        Some(InterpreterSignal::Completed)
    }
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

    fn shown(text: &str) -> Option<InterpreterSignal> {
        Some(InterpreterSignal::ShowMessage(text.to_owned()))
    }

    #[test]
    fn idle_interpreter_does_nothing() {
        let mut interpreter = EventInterpreter::new();
        assert!(!interpreter.is_running());
        assert_eq!(interpreter.resume(true), None);
        assert_eq!(
            (interpreter.message(), interpreter.event_id()),
            (None, None)
        );
    }

    #[test]
    fn messages_block_until_confirm() {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(7, &[message("@3\nYuichi\n  Hi!"), message("Bye")]);
        assert_eq!(
            (interpreter.is_running(), interpreter.event_id()),
            (true, Some(7))
        );
        assert_eq!(interpreter.message(), None, "nothing runs before resume");

        assert_eq!(interpreter.resume(false), shown("Yuichi\n  Hi!"));
        for _ in 0..3 {
            assert_eq!(interpreter.resume(false), None, "still waiting");
        }
        assert_eq!(interpreter.message(), Some("Yuichi\n  Hi!"));

        assert_eq!(interpreter.resume(true), shown("Bye"));
        assert_eq!(interpreter.message(), Some("Bye"));
        assert_eq!(interpreter.resume(true), Some(InterpreterSignal::Completed));
        assert!(!interpreter.is_running());
        assert_eq!(interpreter.message(), None);
    }

    #[test]
    fn extracts_transfer_arguments() {
        // Sample Game, SampleMapA "Dungeon Door" (where it sits inside a
        // condition; lifted to the top level here).
        let mut interpreter = EventInterpreter::new();
        interpreter.start(2, &[command(130, &[-1, 7, 27, 3, 32]), message("after")]);
        assert_eq!(
            interpreter.resume(false),
            Some(InterpreterSignal::MapTransfer {
                target: TRANSFER_TARGET_HERO,
                map_id: 3,
                x: 7,
                y: 27,
                flags: 32,
            })
        );
        // The event continues after the host has moved the player.
        assert!(interpreter.is_running());
        assert_eq!(interpreter.resume(false), shown("after"));
    }

    #[test]
    fn skips_malformed_transfers() {
        let mut interpreter = EventInterpreter::new();
        let short = command(130, &[-1, 7, 27]);
        let negative_map = command(130, &[-1, 7, 27, -1, 0]);
        interpreter.start(0, &[short, negative_map, command(130, &[-1, 1, 2, 4])]);
        assert_eq!(
            interpreter.resume(false),
            Some(InterpreterSignal::MapTransfer {
                target: -1,
                map_id: 4,
                x: 1,
                y: 2,
                flags: 0,
            })
        );
        assert_eq!(
            interpreter.resume(false),
            Some(InterpreterSignal::Completed)
        );
    }

    #[test]
    fn runs_only_top_level_commands() {
        // Sample Game "Innkeeper": a message, a choice (102) whose cases (401)
        // hold nested commands, the branch end (499) and a blank line.
        let mut nested = message("A full recovery it is!");
        nested.branch_depth = 1;
        let commands = [
            message("Welcome!"),
            command(102, &[50]),
            command(401, &[2]),
            nested,
            command(401, &[3]),
            command(499, &[]),
            command(0, &[]),
        ];
        let mut interpreter = EventInterpreter::new();
        interpreter.start(1, &commands);
        assert_eq!(interpreter.resume(false), shown("Welcome!"));
        assert_eq!(interpreter.resume(true), Some(InterpreterSignal::Completed));
    }

    #[test]
    fn empty_and_unsupported_lists_complete_at_once() {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(0, &[]);
        assert_eq!(
            interpreter.resume(false),
            Some(InterpreterSignal::Completed)
        );
        // A common event call (210), as in the Sample Game's encounter events.
        interpreter.start(0, &[command(210, &[500037, 4, 100, 32, 33, -3])]);
        assert_eq!(
            interpreter.resume(false),
            Some(InterpreterSignal::Completed)
        );
        // A message without a string shows an empty box.
        let mut bare = message("");
        bare.str_args.clear();
        interpreter.start(0, &[bare]);
        assert_eq!(interpreter.resume(false), shown(""));
    }

    #[test]
    fn start_replaces_the_running_event() {
        let mut interpreter = EventInterpreter::new();
        interpreter.start(1, &[message("one")]);
        interpreter.resume(false);
        interpreter.start(2, &[message("two")]);
        assert_eq!(
            (interpreter.event_id(), interpreter.message()),
            (Some(2), None)
        );
        assert_eq!(interpreter.resume(false), shown("two"));
    }
}
