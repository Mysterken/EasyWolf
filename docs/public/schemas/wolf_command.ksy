meta:
  id: wolf_command
  title: WOLF RPG event command list
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
  imports:
    - wolf_string
doc: |
  The event command encoding shared by map event pages (`wolf_map.ksy`) and
  common events. An event is a list of commands. Each command has an opcode,
  integer arguments, string arguments and a nesting depth; a few opcodes
  (movement commands) also carry a movement route.

  This file defines only the encoding. What an opcode does is outside the
  scope of the binary format and is documented with the engine's behavior
  notes.

  Callers pass two switches that depend on the file the commands sit in:

  - `is_utf8`: the text encoding (see `wolf_string.ksy`);
  - `has_footer`: whether each command ends with a length-prefixed metadata
    block. Maps of version `0x67` and later, and 3.50+ common events, have it;
    older files omit it.
types:
  event_command:
    doc: |
      One command. The first byte counts the opcode and the integer arguments
      together, so a command with `param_count` of 3 has opcode plus two
      integers. A `param_count` of zero is a bare blank line.
    params:
      - id: is_utf8
        type: bool
      - id: has_footer
        type: bool
    seq:
      - id: param_count
        type: u1
      - id: opcode
        type: u4
        if: param_count > 0
      - id: int_args
        type: s4
        repeat: expr
        repeat-expr: param_count - 1
        if: param_count > 0
      - id: branch_depth
        type: u1
        if: param_count > 0
        doc: Nesting depth of the command inside the event's conditional blocks and loops.
      - id: string_count
        type: u1
        if: param_count > 0
      - id: string_args
        type: wolf_string(is_utf8)
        repeat: expr
        repeat-expr: string_count
        if: param_count > 0
      - id: has_route
        type: u1
        if: param_count > 0
        valid:
          min: 0
          max: 1
        doc: '`1` when a movement route follows.'
      - id: route
        type: movement_route(is_utf8)
        if: param_count > 0 and has_route == 1
      - id: footer_len
        type: u1
        if: has_footer
      - id: footer
        size: footer_len
        if: has_footer
        doc: Metadata block, almost always empty. Not decoded.
    instances:
      is_blank:
        value: param_count == 0 or (opcode == 0 and int_args.size == 0 and string_count == 0)
  movement_route:
    doc: |
      A movement route attached to a movement command: five undecoded bytes, a
      flag byte, and a route command list.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: reserved
        size: 5
      - id: flags
        type: u1
        doc: Route option bits (repeat, ignore blocked moves, and so on). Not decoded.
      - id: commands
        type: route_command_list
  route_command_list:
    doc: |
      A list of move commands: a count, then that many route commands. Map
      event pages store one for their custom move route; movement commands
      store one inside their `movement_route`.
    seq:
      - id: count
        type: u4
      - id: commands
        type: route_command
        repeat: expr
        repeat-expr: count
  route_command:
    seq:
      - id: id
        type: u1
        doc: Move command ID (step, turn, wait, change speed, and so on).
      - id: arg_count
        type: u1
      - id: args
        type: s4
        repeat: expr
        repeat-expr: arg_count
      - id: terminator
        contents: [0x01, 0x00]
