//! `Data/BasicData/CommonEvent.dat`: Common Event metadata and event command bytecode.
//!
//! Layout (little-endian): `u8` indicator (`0x00` = unencrypted),
//! `b"W\0\0OL?FC\0"` magic (byte 5 is `0x55` for UTF-8), `u8` version; with
//! version `0x93` an LZ4 envelope follows. The payload is `event_count: u32`, the
//! events, and a `0x92` footer.
//!
//! Each event: `0x8E`, ID, trigger/condition, argument counts, name, the command
//! stream, description, memo, `0x8F`, argument names, special modes, manual option
//! pages, numeric defaults, `0x90`, color, 100 CSELF names, `0x91`, return variable
//! name, then `0x91` (no return value) or `0x92` + return value + `0x92`.
//!
//! Each command: `param_count: u8`, opcode `u32`, `param_count - 1` int args,
//! branch depth `u8`, `u8` string count + strings, route flag `u8` (`1` = a
//! [`MovementRoute`] follows), `0x00` footer.

use std::io::{Cursor, Read, Seek};

use binrw::{BinRead, Endian};

use crate::bounded::{read_count, read_lz4_envelope};
use crate::error::{ParserError, ParserResult};
use crate::text::{WolfEncoding, WolfString};

pub const COMMON_EVENT_MAGIC: [u8; 9] = [0x57, 0x00, 0x00, 0x4F, 0x4C, 0x00, 0x46, 0x43, 0x00];
pub const COMMON_EVENT_MAGIC_MODE_INDEX: usize = 5;
pub const COMMON_EVENT_MODE_UTF8_BYTE: u8 = 0x55;
pub const COMMON_EVENT_COMPRESSED_VERSION: u8 = 0x93;
pub const COMMON_EVENT_HEADER_BYTE: u8 = 0x8E;
pub const COMMON_EVENT_SEP1: u8 = 0x8F;
pub const COMMON_EVENT_SEP2: u8 = 0x90;
pub const COMMON_EVENT_SEP3: u8 = 0x91;
pub const COMMON_EVENT_SEP4: u8 = 0x92;
pub const COMMON_EVENT_FOOTER_BYTE: u8 = 0x92;
pub const ROUTE_COMMAND_TERMINATOR: [u8; 2] = [0x01, 0x00];

const FILE: &str = "CommonEvent.dat";

/// Upper bounds on the length fields, rejecting corrupt files before allocating.
const MAX_COMMON_EVENTS: usize = 10_000;
const MAX_COMMANDS: usize = 100_000;
const MAX_STRINGS: usize = 10_000;
const MAX_INTS: usize = 10_000;
const MAX_ROUTE_COMMANDS: usize = 10_000;
const CSELF_COUNT: usize = 100;

const COMMAND_FOOTER_BYTE: u8 = 0x00;
const ROUTE_ABSENT: u8 = 0;
const ROUTE_PRESENT: u8 = 1;

/// Trigger condition for a Common Event (low nibble of the condition flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommonEventTrigger {
    CallOnly,
    AutoStart,
    Parallel,
    ParallelAlways,
    Unknown(u8),
}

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

/// A single bytecode event command in a Common Event.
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

    fn blank() -> Self {
        Self {
            command_type: 0,
            int_args: Vec::new(),
            branch_depth: 0,
            str_args: Vec::new(),
            route: None,
        }
    }
}

/// Return value configuration for a Common Event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonEventReturnValue {
    pub label: WolfString,
    /// CSELF slot holding the return value; `0xFFFF_FFFF` when none is selected.
    pub cself_index: u32,
}

/// A deserialized Common Event definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommonEvent {
    pub id: u32,
    pub condition_flags: u8,
    pub condition_variable: i32,
    pub condition_value: i32,
    pub arg_num_count: u8,
    pub arg_str_count: u8,
    pub name: WolfString,
    pub commands: Vec<EventCommand>,
    pub description: WolfString,
    pub memo: WolfString,
    pub arg_names: Vec<WolfString>,
    pub spec_modes: Vec<u8>,
    pub manual_option_strings: Vec<Vec<WolfString>>,
    pub manual_option_values: Vec<Vec<i32>>,
    pub arg_num_default_values: Vec<i32>,
    pub color: u32,
    pub cself_names: Vec<WolfString>,
    pub return_var_name: WolfString,
    pub return_value: Option<CommonEventReturnValue>,
}

impl CommonEvent {
    pub fn trigger_type(&self) -> CommonEventTrigger {
        match self.condition_flags & 0x0F {
            0 => CommonEventTrigger::CallOnly,
            1 => CommonEventTrigger::AutoStart,
            2 => CommonEventTrigger::Parallel,
            3 => CommonEventTrigger::ParallelAlways,
            other => CommonEventTrigger::Unknown(other),
        }
    }

    /// Comparison operator code from the high nibble of the condition flags.
    pub fn condition_operator(&self) -> u8 {
        (self.condition_flags >> 4) & 0x0F
    }
}

/// Complete deserialized `Data/BasicData/CommonEvent.dat` database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WolfCommonEventData {
    pub is_utf8: bool,
    pub events: Vec<CommonEvent>,
    pub footer_byte: u8,
}

impl WolfCommonEventData {
    pub fn from_bytes(bytes: &[u8]) -> ParserResult<Self> {
        let mut cursor = Cursor::new(bytes);
        Self::from_reader(&mut cursor)
    }

    pub fn from_reader<R: Read + Seek>(reader: &mut R) -> ParserResult<Self> {
        let indicator = u8::read_le(reader)?;
        if indicator != 0 {
            return Err(ParserError::Unsupported {
                file: FILE,
                details: format!(
                    "Encrypted CommonEvent files (indicator {indicator:#04X}) are not supported"
                ),
            });
        }

        let mut magic = [0u8; 9];
        reader.read_exact(&mut magic)?;
        let mode = magic[COMMON_EVENT_MAGIC_MODE_INDEX];
        let mut masked = magic;
        masked[COMMON_EVENT_MAGIC_MODE_INDEX] = 0;
        if masked != COMMON_EVENT_MAGIC {
            return Err(ParserError::InvalidMagic {
                file: FILE,
                expected: "W\\0\\0OL[U/\\0]FC\\0".into(),
                found: format!("{magic:02X?}"),
            });
        }
        let is_utf8 = mode == COMMON_EVENT_MODE_UTF8_BYTE;
        let encoding = WolfEncoding::from_is_utf8(is_utf8);

        let version = u8::read_le(reader)?;
        let payload = if version == COMMON_EVENT_COMPRESSED_VERSION {
            read_lz4_envelope(reader, FILE)?
        } else {
            let mut remaining = Vec::new();
            reader.read_to_end(&mut remaining)?;
            remaining
        };

        let p = &mut Cursor::new(payload.as_slice());
        let event_count = read_count(p, FILE, "common event count", MAX_COMMON_EVENTS)?;
        let events = (0..event_count)
            .map(|_| read_event(p, encoding))
            .collect::<ParserResult<Vec<_>>>()?;

        let footer_byte = u8::read_le(p)?;
        expect_byte(footer_byte, COMMON_EVENT_FOOTER_BYTE)?;

        Ok(Self {
            is_utf8,
            events,
            footer_byte,
        })
    }

    pub fn get_event(&self, id: u32) -> Option<&CommonEvent> {
        self.events.iter().find(|ev| ev.id == id)
    }

    pub fn get_event_by_name(&self, name: &str) -> Option<&CommonEvent> {
        self.events.iter().find(|ev| ev.name.as_str() == name)
    }
}

type Payload<'a> = Cursor<&'a [u8]>;

fn read_event(p: &mut Payload<'_>, encoding: WolfEncoding) -> ParserResult<CommonEvent> {
    expect_byte(u8::read_le(p)?, COMMON_EVENT_HEADER_BYTE)?;

    let id = u32::read_le(p)?;
    let condition_flags = u8::read_le(p)?;
    let condition_variable = i32::read_le(p)?;
    let condition_value = i32::read_le(p)?;
    let arg_num_count = u8::read_le(p)?;
    let arg_str_count = u8::read_le(p)?;
    let name = read_str(p, encoding)?;

    let command_count = read_count(p, FILE, "command count", MAX_COMMANDS)?;
    let commands = (0..command_count)
        .map(|_| read_command(p, encoding))
        .collect::<ParserResult<Vec<_>>>()?;

    let description = read_str(p, encoding)?;
    let memo = read_str(p, encoding)?;
    expect_byte(u8::read_le(p)?, COMMON_EVENT_SEP1)?;

    let arg_names_count = read_count(p, FILE, "argument names count", MAX_STRINGS)?;
    let arg_names = read_strs(p, arg_names_count, encoding)?;

    let spec_modes_count = read_count(p, FILE, "special modes count", MAX_INTS)?;
    let mut spec_modes = vec![0u8; spec_modes_count];
    p.read_exact(&mut spec_modes)?;

    let opt_str_count = read_count(p, FILE, "option string page count", MAX_STRINGS)?;
    let manual_option_strings = (0..opt_str_count)
        .map(|_| {
            let page_len = read_count(p, FILE, "option string count", MAX_STRINGS)?;
            read_strs(p, page_len, encoding)
        })
        .collect::<ParserResult<Vec<_>>>()?;

    let opt_val_count = read_count(p, FILE, "option value page count", MAX_INTS)?;
    let manual_option_values = (0..opt_val_count)
        .map(|_| {
            let page_len = read_count(p, FILE, "option value count", MAX_INTS)?;
            read_i32s(p, page_len)
        })
        .collect::<ParserResult<Vec<_>>>()?;

    let defaults_count = read_count(p, FILE, "default values count", MAX_INTS)?;
    let arg_num_default_values = read_i32s(p, defaults_count)?;
    expect_byte(u8::read_le(p)?, COMMON_EVENT_SEP2)?;

    let color = u32::read_le(p)?;
    let cself_names = read_strs(p, CSELF_COUNT, encoding)?;
    expect_byte(u8::read_le(p)?, COMMON_EVENT_SEP3)?;

    let return_var_name = read_str(p, encoding)?;
    let return_value = match u8::read_le(p)? {
        COMMON_EVENT_SEP3 => None,
        COMMON_EVENT_SEP4 => {
            let label = read_str(p, encoding)?;
            let cself_index = u32::read_le(p)?;
            expect_byte(u8::read_le(p)?, COMMON_EVENT_SEP4)?;
            Some(CommonEventReturnValue { label, cself_index })
        }
        other => {
            return Err(ParserError::InvalidMagic {
                file: FILE,
                expected: format!("{COMMON_EVENT_SEP3:#04X} or {COMMON_EVENT_SEP4:#04X}"),
                found: format!("{other:#04X}"),
            });
        }
    };

    Ok(CommonEvent {
        id,
        condition_flags,
        condition_variable,
        condition_value,
        arg_num_count,
        arg_str_count,
        name,
        commands,
        description,
        memo,
        arg_names,
        spec_modes,
        manual_option_strings,
        manual_option_values,
        arg_num_default_values,
        color,
        cself_names,
        return_var_name,
        return_value,
    })
}

fn read_command(p: &mut Payload<'_>, encoding: WolfEncoding) -> ParserResult<EventCommand> {
    let param_count = u8::read_le(p)?;
    if param_count == 0 {
        // Not seen in editor output, where a blank line is a 1-parameter opcode 0;
        // accepted as a bare `[0x00, 0x00]` blank line.
        expect_byte(u8::read_le(p)?, COMMAND_FOOTER_BYTE)?;
        return Ok(EventCommand::blank());
    }

    let command_type = u32::read_le(p)?;
    let int_args = read_i32s(p, usize::from(param_count - 1))?;
    let branch_depth = u8::read_le(p)?;
    let string_count = u8::read_le(p)?;
    let str_args = read_strs(p, usize::from(string_count), encoding)?;

    let route = match u8::read_le(p)? {
        ROUTE_ABSENT => None,
        ROUTE_PRESENT => Some(read_route(p)?),
        other => {
            return Err(ParserError::CorruptedData {
                file: FILE,
                details: format!("Invalid has_route indicator: {other:#04X}"),
            });
        }
    };
    expect_byte(u8::read_le(p)?, COMMAND_FOOTER_BYTE)?;

    Ok(EventCommand {
        command_type,
        int_args,
        branch_depth,
        str_args,
        route,
    })
}

fn read_route(p: &mut Payload<'_>) -> ParserResult<MovementRoute> {
    let mut unknown = [0u8; 5];
    p.read_exact(&mut unknown)?;
    let flags = u8::read_le(p)?;

    let command_count = read_count(p, FILE, "route command count", MAX_ROUTE_COMMANDS)?;
    let commands = (0..command_count)
        .map(|_| {
            let id = u8::read_le(p)?;
            let arg_count = u8::read_le(p)?;
            let args = read_i32s(p, usize::from(arg_count))?;
            let mut terminator = [0u8; 2];
            p.read_exact(&mut terminator)?;
            if terminator != ROUTE_COMMAND_TERMINATOR {
                return Err(ParserError::InvalidMagic {
                    file: FILE,
                    expected: format!("{ROUTE_COMMAND_TERMINATOR:02X?}"),
                    found: format!("{terminator:02X?}"),
                });
            }
            Ok(RouteCommand { id, args })
        })
        .collect::<ParserResult<Vec<_>>>()?;

    Ok(MovementRoute {
        unknown,
        flags,
        commands,
    })
}

fn expect_byte(found: u8, expected: u8) -> ParserResult<()> {
    if found != expected {
        return Err(ParserError::InvalidMagic {
            file: FILE,
            expected: format!("{expected:#04X}"),
            found: format!("{found:#04X}"),
        });
    }
    Ok(())
}

fn read_str(p: &mut Payload<'_>, encoding: WolfEncoding) -> ParserResult<WolfString> {
    Ok(WolfString::read_with_encoding(p, Endian::Little, encoding)?)
}

/// Reads `count` strings; `count` must already be bounded by the caller.
fn read_strs(
    p: &mut Payload<'_>,
    count: usize,
    encoding: WolfEncoding,
) -> ParserResult<Vec<WolfString>> {
    (0..count).map(|_| read_str(p, encoding)).collect()
}

/// Reads `count` `i32`s; `count` must already be bounded by the caller.
fn read_i32s(p: &mut Payload<'_>, count: usize) -> ParserResult<Vec<i32>> {
    (0..count).map(|_| Ok(i32::read_le(p)?)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// "マップ" in Shift-JIS.
    const MAP_SJIS: [u8; 6] = [0x83, 0x7D, 0x83, 0x62, 0x83, 0x76];
    /// Any version other than [`COMMON_EVENT_COMPRESSED_VERSION`] stores the payload directly.
    const PLAIN_VERSION: u8 = 0x90;
    /// Bytes before the payload: indicator, magic, version.
    const HEADER_LEN: usize = 11;

    fn u32le(v: u32) -> [u8; 4] {
        v.to_le_bytes()
    }

    fn i32le(v: i32) -> [u8; 4] {
        v.to_le_bytes()
    }

    fn wolf_str(bytes: &[u8]) -> Vec<u8> {
        let mut out = u32le(u32::try_from(bytes.len() + 1).unwrap()).to_vec();
        out.extend_from_slice(bytes);
        out.push(0);
        out
    }

    /// File offsets of the markers in a [`build`] result.
    #[derive(Debug, Default)]
    struct Offsets {
        header: usize,
        route_terminator: usize,
        sep1: usize,
        sep2: usize,
        sep3: usize,
        return_indicator: usize,
        sep4: Option<usize>,
    }

    /// One event (ID 7, named `name`) with four commands, wrapped in an
    /// uncompressed file. Commands:
    /// 0. blank line (1 parameter, opcode 0);
    /// 1. opcode 101, int arg 42, depth 1, string `name`;
    /// 2. opcode 201 with a two-step route;
    /// 3. bare `[0x00, 0x00]` blank line.
    fn build(mode: u8, name: &[u8], with_return: bool) -> (Vec<u8>, Offsets) {
        let mut b = vec![0x00];
        let mut magic = COMMON_EVENT_MAGIC;
        magic[COMMON_EVENT_MAGIC_MODE_INDEX] = mode;
        b.extend(magic);
        b.push(PLAIN_VERSION);
        let mut o = Offsets::default();

        b.extend(u32le(1));
        o.header = b.len();
        b.push(COMMON_EVENT_HEADER_BYTE);
        b.extend(u32le(7));
        b.push(0x21); // AutoStart, operator 2
        b.extend(i32le(2_000_001));
        b.extend(i32le(-3));
        b.push(2);
        b.push(1);
        b.extend(wolf_str(name));

        b.extend(u32le(4));
        b.extend([1, 0, 0, 0, 0, 0, 0, ROUTE_ABSENT, COMMAND_FOOTER_BYTE]);
        b.push(2);
        b.extend(u32le(101));
        b.extend(i32le(42));
        b.extend([1, 1]);
        b.extend(wolf_str(name));
        b.extend([ROUTE_ABSENT, COMMAND_FOOTER_BYTE]);
        b.push(1);
        b.extend(u32le(201));
        b.extend([0, 0, ROUTE_PRESENT]);
        b.extend([1, 2, 3, 4, 5]); // unknown
        b.push(0x03); // flags
        b.extend(u32le(2));
        b.extend([0x0A, 0]);
        o.route_terminator = b.len();
        b.extend(ROUTE_COMMAND_TERMINATOR);
        b.extend([0x0B, 2]);
        b.extend(i32le(5));
        b.extend(i32le(-6));
        b.extend(ROUTE_COMMAND_TERMINATOR);
        b.push(COMMAND_FOOTER_BYTE);
        b.extend([0, COMMAND_FOOTER_BYTE]);

        b.extend(wolf_str(b"description"));
        b.extend(wolf_str(b"memo"));
        o.sep1 = b.len();
        b.push(COMMON_EVENT_SEP1);
        b.extend(u32le(2));
        b.extend(wolf_str(b"arg0"));
        b.extend(wolf_str(b"arg1"));
        b.extend(u32le(3));
        b.extend([1, 0, 2]); // special modes
        b.extend(u32le(1)); // one option string page
        b.extend(u32le(2));
        b.extend(wolf_str(b"yes"));
        b.extend(wolf_str(b"no"));
        b.extend(u32le(1)); // one option value page
        b.extend(u32le(2));
        b.extend(i32le(1));
        b.extend(i32le(0));
        b.extend(u32le(2)); // numeric defaults
        b.extend(i32le(10));
        b.extend(i32le(-1));
        o.sep2 = b.len();
        b.push(COMMON_EVENT_SEP2);
        b.extend(u32le(4)); // color
        for i in 0..CSELF_COUNT {
            b.extend(wolf_str(format!("cself{i}").as_bytes()));
        }
        o.sep3 = b.len();
        b.push(COMMON_EVENT_SEP3);
        b.extend(wolf_str(b"result"));
        o.return_indicator = b.len();
        if with_return {
            b.push(COMMON_EVENT_SEP4);
            b.extend(wolf_str(b"Money"));
            b.extend(u32le(5));
            o.sep4 = Some(b.len());
            b.push(COMMON_EVENT_SEP4);
        } else {
            b.push(COMMON_EVENT_SEP3);
        }
        b.push(COMMON_EVENT_FOOTER_BYTE);
        (b, o)
    }

    fn utf8_file() -> (Vec<u8>, Offsets) {
        build(COMMON_EVENT_MODE_UTF8_BYTE, "マップ".as_bytes(), true)
    }

    fn compress(file: &[u8]) -> Vec<u8> {
        let payload = &file[HEADER_LEN..];
        let compressed = lz4_flex::block::compress(payload);
        let mut b = file[..HEADER_LEN - 1].to_vec();
        b.push(COMMON_EVENT_COMPRESSED_VERSION);
        b.extend(u32le(u32::try_from(payload.len()).unwrap()));
        b.extend(u32le(u32::try_from(compressed.len()).unwrap()));
        b.extend(compressed);
        b
    }

    fn assert_invalid_magic(bytes: &[u8]) {
        let result = WolfCommonEventData::from_bytes(bytes);
        assert!(
            matches!(result, Err(ParserError::InvalidMagic { .. })),
            "{result:?}"
        );
    }

    fn assert_parsed_event(data: &WolfCommonEventData) {
        assert_eq!(data.events.len(), 1);
        assert_eq!(data.footer_byte, COMMON_EVENT_FOOTER_BYTE);
        let ev = &data.events[0];
        assert_eq!(ev.id, 7);
        assert_eq!(ev.name.as_str(), "マップ");
        assert_eq!(ev.trigger_type(), CommonEventTrigger::AutoStart);
        assert_eq!(ev.condition_operator(), 2);
        assert_eq!((ev.condition_variable, ev.condition_value), (2_000_001, -3));
        assert_eq!((ev.arg_num_count, ev.arg_str_count), (2, 1));
        assert_eq!(ev.commands.len(), 4);

        let message = &ev.commands[1];
        assert_eq!(message.command_type, 101);
        assert_eq!(message.int_args, vec![42]);
        assert_eq!(message.branch_depth, 1);
        assert_eq!(message.str_args, vec![WolfString::new("マップ")]);
        assert_eq!(message.route, None);

        let route = ev.commands[2].route.as_ref().unwrap();
        assert_eq!(route.unknown, [1, 2, 3, 4, 5]);
        assert_eq!(route.flags, 0x03);
        assert_eq!(
            route.commands,
            vec![
                RouteCommand {
                    id: 0x0A,
                    args: vec![]
                },
                RouteCommand {
                    id: 0x0B,
                    args: vec![5, -6]
                },
            ]
        );

        assert_eq!(ev.description.as_str(), "description");
        assert_eq!(ev.memo.as_str(), "memo");
        assert_eq!(ev.arg_names.len(), 2);
        assert_eq!(ev.spec_modes, vec![1, 0, 2]);
        assert_eq!(
            ev.manual_option_strings,
            vec![vec![WolfString::new("yes"), WolfString::new("no")]]
        );
        assert_eq!(ev.manual_option_values, vec![vec![1, 0]]);
        assert_eq!(ev.arg_num_default_values, vec![10, -1]);
        assert_eq!(ev.color, 4);
        assert_eq!(ev.cself_names.len(), CSELF_COUNT);
        assert_eq!(ev.cself_names[99].as_str(), "cself99");
        assert_eq!(ev.return_var_name.as_str(), "result");
    }

    #[test]
    fn parses_utf8_event() {
        let data = WolfCommonEventData::from_bytes(&utf8_file().0).unwrap();
        assert!(data.is_utf8);
        assert_parsed_event(&data);
        assert_eq!(
            data.events[0].return_value,
            Some(CommonEventReturnValue {
                label: WolfString::new("Money"),
                cself_index: 5,
            })
        );
    }

    #[test]
    fn parses_shift_jis_event_without_return_value() {
        let (bytes, _) = build(0x00, &MAP_SJIS, false);
        let data = WolfCommonEventData::from_bytes(&bytes).unwrap();
        assert!(!data.is_utf8);
        assert_parsed_event(&data);
        assert_eq!(data.events[0].return_value, None);
    }

    #[test]
    fn parses_compressed_payload() {
        let plain = WolfCommonEventData::from_bytes(&utf8_file().0).unwrap();
        let compressed = WolfCommonEventData::from_bytes(&compress(&utf8_file().0)).unwrap();
        assert_eq!(compressed, plain);
    }

    #[test]
    fn looks_up_events() {
        let data = WolfCommonEventData::from_bytes(&utf8_file().0).unwrap();
        assert_eq!(data.get_event(7).map(|ev| ev.id), Some(7));
        assert!(data.get_event(0).is_none());
        assert_eq!(data.get_event_by_name("マップ").map(|ev| ev.id), Some(7));
        assert!(data.get_event_by_name("missing").is_none());
    }

    #[test]
    fn discriminates_blank_commands() {
        let data = WolfCommonEventData::from_bytes(&utf8_file().0).unwrap();
        let commands = &data.events[0].commands;
        let blank: Vec<_> = commands.iter().map(EventCommand::is_blank).collect();
        assert_eq!(blank, vec![true, false, false, true]);
        // Both blank encodings produce the same command.
        assert_eq!(commands[0], commands[3]);
        assert_eq!(commands[0], EventCommand::blank());

        // Opcode 0 with an argument is not blank.
        let mut with_arg = EventCommand::blank();
        with_arg.int_args.push(1);
        assert!(!with_arg.is_blank());
        let mut with_str = EventCommand::blank();
        with_str.str_args.push(WolfString::new(""));
        assert!(!with_str.is_blank());
    }

    #[test]
    fn decodes_trigger_types() {
        let mut ev = WolfCommonEventData::from_bytes(&utf8_file().0)
            .unwrap()
            .events[0]
            .clone();
        let cases = [
            (0x00, CommonEventTrigger::CallOnly, 0),
            (0x21, CommonEventTrigger::AutoStart, 2),
            (0x12, CommonEventTrigger::Parallel, 1),
            (0x53, CommonEventTrigger::ParallelAlways, 5),
            (0xFF, CommonEventTrigger::Unknown(0x0F), 0x0F),
        ];
        for (flags, trigger, operator) in cases {
            ev.condition_flags = flags;
            assert_eq!(ev.trigger_type(), trigger, "flags {flags:#04X}");
            assert_eq!(ev.condition_operator(), operator, "flags {flags:#04X}");
        }
    }

    #[test]
    fn rejects_encrypted_indicator() {
        let mut bytes = utf8_file().0;
        bytes[0] = 0x01;
        assert!(matches!(
            WolfCommonEventData::from_bytes(&bytes),
            Err(ParserError::Unsupported { .. })
        ));
    }

    #[test]
    fn rejects_invalid_magic() {
        let mut bytes = utf8_file().0;
        bytes[8] = b'M'; // "FM" (a map/database magic) instead of "FC"
        assert_invalid_magic(&bytes);
    }

    #[test]
    fn rejects_invalid_header_byte() {
        let (mut bytes, o) = utf8_file();
        bytes[o.header] = 0x8D;
        assert_invalid_magic(&bytes);
    }

    #[test]
    fn rejects_invalid_separators() {
        let (bytes, o) = utf8_file();
        for offset in [o.sep1, o.sep2, o.sep3, o.return_indicator, o.sep4.unwrap()] {
            let mut corrupt = bytes.clone();
            corrupt[offset] = 0x00;
            assert_invalid_magic(&corrupt);
        }
    }

    #[test]
    fn rejects_invalid_footer() {
        let mut bytes = utf8_file().0;
        *bytes.last_mut().unwrap() = 0x91;
        assert_invalid_magic(&bytes);
    }

    #[test]
    fn rejects_corrupt_route_terminator() {
        let (bytes, o) = utf8_file();
        for (index, value) in [(0, 0x02), (1, 0x01)] {
            let mut corrupt = bytes.clone();
            corrupt[o.route_terminator + index] = value;
            assert_invalid_magic(&corrupt);
        }
    }

    #[test]
    fn rejects_invalid_route_indicator() {
        let (mut bytes, o) = utf8_file();
        // The blank line's route flag sits two bytes before the second command.
        let first_command = o.header + 20 + wolf_str("マップ".as_bytes()).len();
        bytes[first_command + 7] = 0x02;
        assert!(matches!(
            WolfCommonEventData::from_bytes(&bytes),
            Err(ParserError::CorruptedData { .. })
        ));
    }

    #[test]
    fn rejects_excessive_event_count() {
        let mut bytes = utf8_file().0;
        bytes[HEADER_LEN..HEADER_LEN + 4].copy_from_slice(&u32le(u32::MAX));
        assert!(matches!(
            WolfCommonEventData::from_bytes(&bytes),
            Err(ParserError::CorruptedData { .. })
        ));
    }

    #[test]
    fn rejects_truncated_input() {
        let (bytes, o) = utf8_file();
        let cuts = [
            0,
            5,
            HEADER_LEN,
            HEADER_LEN + 2,
            o.header,
            o.header + 3,
            o.route_terminator,
            o.sep1,
            o.sep2,
            o.sep3,
            o.return_indicator,
            bytes.len() - 1,
        ];
        for len in cuts {
            assert!(
                WolfCommonEventData::from_bytes(&bytes[..len]).is_err(),
                "length {len} parsed"
            );
        }
        let compressed = compress(&bytes);
        assert!(WolfCommonEventData::from_bytes(&compressed[..compressed.len() - 1]).is_err());
    }
}
