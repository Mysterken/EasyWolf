//! Event command bytecode, shared by `CommonEvent.dat` and `Map*.mps` event pages.
//!
//! Each command: `param_count: u8`, opcode `u32`, `param_count - 1` int args,
//! branch depth `u8`, `u8` string count + strings, route flag `u8` (`1` = a
//! [`MovementRoute`] follows), then a `0x00` footer. Maps before version
//! `0x67` omit the footer, ending the command at the route flag (or the route).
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

pub const ROUTE_COMMAND_TERMINATOR: [u8; 2] = [0x01, 0x00];

/// Upper bound on a route command list, rejecting corrupt files before allocating.
const MAX_ROUTE_COMMANDS: usize = 10_000;

pub(crate) const COMMAND_FOOTER_BYTE: u8 = 0x00;
pub(crate) const ROUTE_ABSENT: u8 = 0;
pub(crate) const ROUTE_PRESENT: u8 = 1;

/// A movement route command embedded inside an event command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteCommand {
    pub id: u8,
    pub args: Vec<i32>,
}

/// Movement route data attached to movement event commands (e.g. opcode 201).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovementRoute {
    pub unknown: [u8; 5],
    pub flags: u8,
    pub commands: Vec<RouteCommand>,
}

/// A single bytecode event command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventCommand {
    pub command_type: u32,
    pub int_args: Vec<i32>,
    pub branch_depth: u8,
    pub str_args: Vec<WolfString>,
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

/// Whether each command ends with a `0x00` footer byte.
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
    if param_count == 0 {
        // Not seen in editor output, where a blank line is a 1-parameter opcode 0;
        // accepted as a bare `[0x00, 0x00]` blank line.
        expect_byte(file, u8::read_le(p)?, COMMAND_FOOTER_BYTE)?;
        return Ok(EventCommand::blank());
    }

    let command_type = u32::read_le(p)?;
    let int_args = read_i32s(p, usize::from(param_count - 1))?;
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
    if footer == CommandFooter::Present {
        expect_byte(file, u8::read_le(p)?, COMMAND_FOOTER_BYTE)?;
    }

    Ok(EventCommand {
        command_type,
        int_args,
        branch_depth,
        str_args,
        route,
    })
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
