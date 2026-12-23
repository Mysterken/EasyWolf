//! Event command bytecode, shared by `CommonEvent.dat` and `Map*.mps` event pages.
//!
//! Each command: `param_count: u8`, opcode `u32`, `param_count - 1` int args,
//! branch depth `u8`, `u8` string count + strings, route flag `u8` (`1` = a
//! [`MovementRoute`] follows), then (editor v3.50+) a trailing metadata block:
//! `extra_len: u8` and `extra_len` bytes, almost always empty. Older formats
//! omit the block, ending the command at the route flag (or the route).
//!
//! A movement route: 5 unknown bytes, flags `u8`, then a route command list:
//! `count: u32` and, per command, ID `u8`, `arg_count: u8`, `arg_count` `i32`
//! args and a `[0x01, 0x00]` terminator. Map event pages carry a route command
//! list of their own (their custom move route).

use std::io::{Cursor, Read};

use binrw::{BinRead, Endian};

use crate::bounded::read_count;
use crate::error::{ParserError, ParserResult};
use crate::text::{WolfEncoding, WolfString};

/// Two-byte terminator (`0x01 0x00`) that ends every route command in the stream.
pub const ROUTE_COMMAND_TERMINATOR: [u8; 2] = [0x01, 0x00];

/// Upper bound on a route command list, rejecting corrupt files before allocating.
const MAX_ROUTE_COMMANDS: usize = 10_000;

pub(crate) const ROUTE_ABSENT: u8 = 0;
pub(crate) const ROUTE_PRESENT: u8 = 1;

/// A movement route command embedded inside an event command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteCommand {
    /// Route command ID (the editor's movement step kind).
    pub id: u8,
    /// Command arguments, `arg_count` signed 32-bit values.
    pub args: Vec<i32>,
}

/// Movement route data attached to movement event commands (e.g. opcode 201).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovementRoute {
    /// Five leading bytes of the route record, kept verbatim and not decoded.
    pub unknown: [u8; 5],
    /// Route option flags, kept as stored.
    pub flags: u8,
    /// The route's command list, in execution order.
    pub commands: Vec<RouteCommand>,
}

/// A single bytecode event command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventCommand {
    /// Command opcode (`u32`); `0` is a blank editor line.
    pub command_type: u32,
    /// Integer arguments (`param_count - 1` signed 32-bit values).
    pub int_args: Vec<i32>,
    /// Nesting depth of the command inside its branch or loop blocks.
    pub branch_depth: u8,
    /// String arguments, decoded with the file's text encoding.
    pub str_args: Vec<WolfString>,
    /// The attached movement route, when the route flag is `1`; `None` otherwise.
    pub route: Option<MovementRoute>,
}

impl EventCommand {
    /// True for an empty editor line: opcode 0 with no arguments.
    pub fn is_blank(&self) -> bool {
        self.command_type == 0 && self.int_args.is_empty() && self.str_args.is_empty()
    }

    pub(crate) fn blank() -> Self {
        Self {
            command_type: 0,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }
}

/// Whether each command ends with a length-prefixed trailing metadata block
/// (`extra_len: u8` followed by `extra_len` bytes; editor v3.50+ formats).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandFooter {
    Present,
    Absent,
}

pub(crate) type Payload<'a> = Cursor<&'a [u8]>;

/// Reads one command; errors name `file`.
pub(crate) fn read_command(
    p: &mut Payload<'_>,
    file: &'static str,
    encoding: WolfEncoding,
    footer: CommandFooter,
) -> ParserResult<EventCommand> {
    let param_count = u8::read_le(p)?;
    let Some(int_arg_count) = param_count.checked_sub(1) else {
        // Not seen in editor output, where a blank line is a 1-parameter opcode 0;
        // accepted as a bare blank line.
        skip_command_extra(p, footer)?;
        return Ok(EventCommand::blank());
    };

    let command_type = u32::read_le(p)?;
    let int_args = read_i32s(p, usize::from(int_arg_count))?;
    let branch_depth = u8::read_le(p)?;
    let string_count = u8::read_le(p)?;
    let str_args = read_strs(p, usize::from(string_count), encoding)?;

    let route = match u8::read_le(p)? {
        ROUTE_ABSENT => None,
        ROUTE_PRESENT => Some(read_route(p, file)?),
        other => {
            return Err(ParserError::CorruptedData {
                file,
                details: format!("Invalid has_route indicator: {other:#04X}"),
            });
        }
    };
    skip_command_extra(p, footer)?;

    Ok(EventCommand {
        command_type,
        int_args,
        branch_depth,
        str_args,
        route,
    })
}

/// Consumes the trailing metadata block of a command when the format has one.
/// Almost always empty (`extra_len == 0`); the content is not interpreted.
fn skip_command_extra(p: &mut Payload<'_>, footer: CommandFooter) -> ParserResult<()> {
    if footer == CommandFooter::Present {
        let extra_len = usize::from(u8::read_le(p)?);
        let mut extra = vec![0u8; extra_len];
        p.read_exact(&mut extra)?;
    }
    Ok(())
}

impl MovementRoute {
    /// Reads a route record held on its own, as a save keeps a character's route: the five
    /// leading bytes, the flags, then the counted commands. Bytes after the last command are
    /// an error.
    pub fn from_record(bytes: &[u8]) -> ParserResult<Self> {
        let mut p = Cursor::new(bytes);
        let route = read_route(&mut p, "saved route")?;
        if usize::try_from(p.position()).ok() != Some(bytes.len()) {
            return Err(ParserError::CorruptedData {
                file: "saved route",
                details: "bytes left after the last command".to_owned(),
            });
        }
        Ok(route)
    }

    /// The record [`Self::from_record`] reads back. A command with more than 255 arguments
    /// keeps its first 255.
    pub fn to_record(&self) -> Vec<u8> {
        let mut out = self.unknown.to_vec();
        out.push(self.flags);
        out.extend_from_slice(
            &u32::try_from(self.commands.len())
                .unwrap_or(0)
                .to_le_bytes(),
        );
        for command in &self.commands {
            let args = u8::try_from(command.args.len()).unwrap_or(u8::MAX);
            out.extend_from_slice(&[command.id, args]);
            for arg in command.args.iter().take(usize::from(args)) {
                out.extend_from_slice(&arg.to_le_bytes());
            }
            out.extend_from_slice(&ROUTE_COMMAND_TERMINATOR);
        }
        out
    }
}

fn read_route(p: &mut Payload<'_>, file: &'static str) -> ParserResult<MovementRoute> {
    let mut unknown = [0u8; 5];
    p.read_exact(&mut unknown)?;
    let flags = u8::read_le(p)?;
    let commands = read_route_commands(p, file)?;
    Ok(MovementRoute {
        unknown,
        flags,
        commands,
    })
}

/// Reads a `count: u32`-prefixed route command list.
pub(crate) fn read_route_commands(
    p: &mut Payload<'_>,
    file: &'static str,
) -> ParserResult<Vec<RouteCommand>> {
    let count = read_count(p, file, "route command count", MAX_ROUTE_COMMANDS)?;
    (0..count)
        .map(|_| {
            let id = u8::read_le(p)?;
            let arg_count = u8::read_le(p)?;
            let args = read_i32s(p, usize::from(arg_count))?;
            let mut terminator = [0u8; 2];
            p.read_exact(&mut terminator)?;
            if terminator != ROUTE_COMMAND_TERMINATOR {
                return Err(ParserError::InvalidMagic {
                    file,
                    expected: format!("{ROUTE_COMMAND_TERMINATOR:02X?}"),
                    found: format!("{terminator:02X?}"),
                });
            }
            Ok(RouteCommand { id, args })
        })
        .collect()
}

/// Fails with [`ParserError::InvalidMagic`] unless `found == expected`.
pub(crate) fn expect_byte(file: &'static str, found: u8, expected: u8) -> ParserResult<()> {
    if found != expected {
        return Err(ParserError::InvalidMagic {
            file,
            expected: format!("{expected:#04X}"),
            found: format!("{found:#04X}"),
        });
    }
    Ok(())
}

pub(crate) fn read_str(p: &mut Payload<'_>, encoding: WolfEncoding) -> ParserResult<WolfString> {
    Ok(WolfString::read_with_encoding(p, Endian::Little, encoding)?)
}

/// Reads `count` strings; `count` must already be bounded by the caller.
pub(crate) fn read_strs(
    p: &mut Payload<'_>,
    count: usize,
    encoding: WolfEncoding,
) -> ParserResult<Vec<WolfString>> {
    (0..count).map(|_| read_str(p, encoding)).collect()
}

/// Reads `count` `i32`s; `count` must already be bounded by the caller.
pub(crate) fn read_i32s(p: &mut Payload<'_>, count: usize) -> ParserResult<Vec<i32>> {
    (0..count).map(|_| Ok(i32::read_le(p)?)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opcode 101 with one int arg, no strings, no route; `tail` is whatever follows.
    fn command_bytes(tail: &[u8]) -> Vec<u8> {
        let mut b = vec![2];
        b.extend(101u32.to_le_bytes());
        b.extend(42i32.to_le_bytes());
        b.extend([0, 0, ROUTE_ABSENT]);
        b.extend(tail);
        b
    }

    fn end_of(bytes: &[u8]) -> u64 {
        u64::try_from(bytes.len()).unwrap()
    }

    fn read(bytes: &[u8], footer: CommandFooter) -> (ParserResult<EventCommand>, u64) {
        let mut p = Cursor::new(bytes);
        let result = read_command(&mut p, "test", WolfEncoding::ShiftJis, footer);
        (result, p.position())
    }

    #[test]
    fn empty_trailing_metadata_is_consumed() {
        let bytes = command_bytes(&[0]);
        let (cmd, pos) = read(&bytes, CommandFooter::Present);
        assert_eq!(cmd.unwrap().int_args, vec![42]);
        assert_eq!(pos, end_of(&bytes));
    }

    #[test]
    fn non_empty_trailing_metadata_is_skipped() {
        let bytes = command_bytes(&[3, 0xAA, 0xBB, 0xCC]);
        let (cmd, pos) = read(&bytes, CommandFooter::Present);
        assert_eq!(cmd.unwrap().command_type, 101);
        assert_eq!(pos, end_of(&bytes));
    }

    #[test]
    fn maximum_length_trailing_metadata_is_skipped() {
        let mut tail = vec![u8::MAX];
        tail.extend([0x55; u8::MAX as usize]);
        let bytes = command_bytes(&tail);
        let (cmd, pos) = read(&bytes, CommandFooter::Present);
        assert!(cmd.is_ok());
        assert_eq!(pos, end_of(&bytes));
    }

    #[test]
    fn truncated_trailing_metadata_is_an_error() {
        let bytes = command_bytes(&[3, 0xAA]);
        assert!(read(&bytes, CommandFooter::Present).0.is_err());
    }

    #[test]
    fn absent_footer_reads_no_trailing_bytes() {
        let bytes = command_bytes(&[7, 7]);
        let (cmd, pos) = read(&bytes, CommandFooter::Absent);
        assert!(cmd.is_ok());
        assert_eq!(pos, end_of(&bytes) - 2);
    }

    #[test]
    fn blank_command_skips_its_trailing_metadata_only_with_a_footer() {
        let (cmd, pos) = read(&[0, 2, 9, 9], CommandFooter::Present);
        assert!(cmd.unwrap().is_blank());
        assert_eq!(pos, 4);

        let (cmd, pos) = read(&[0, 2, 9, 9], CommandFooter::Absent);
        assert!(cmd.unwrap().is_blank());
        assert_eq!(pos, 1);
    }
}
