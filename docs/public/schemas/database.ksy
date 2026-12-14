meta:
  id: database
  title: WOLF RPG database records (DataBase.dat, CDataBase.dat, SysDatabase.dat)
  file-extension: dat
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
  imports:
    - wolf_string
doc: |
  The row data of a WOLF RPG database. `Data/BasicData/` holds three of them,
  each a `.project` / `.dat` pair:

  | Database           | Files                                  | Holds                                   |
  |--------------------|----------------------------------------|-----------------------------------------|
  | User database      | `DataBase.dat`, `DataBase.project`     | the game's own tables                   |
  | Changeable database| `CDataBase.dat`, `CDataBase.project`   | tables that change while the game runs  |
  | System database    | `SysDatabase.dat`, `SysDatabase.project` | engine tables: system variables, sound lists, character sprites, text colors, panoramas, transitions, positions |

  The `.dat` (this schema) holds the values. The `.project` (see
  `database_project.ksy`) holds the names: type names, field names, row names,
  and the field kinds. Joining the two gives a named table.

  A `.dat` is a list of types. Each type is a table: a list of fields and a list
  of rows. A field is either an integer or a string. The type record does not
  say which; it gives each field an *index info*:

  - `1000 <= index_info < 2000`: an integer field, in integer slot
    `index_info - 1000`;
  - `2000 <= index_info < 3000`: a string field, in string slot
    `index_info - 2000`;
  - any other value (below 1000, or 3000 and above): the field has no slot, and
    a row stores nothing for it.

  Every row then stores all its integers (one `s4` per integer slot), followed
  by all its strings. A Game.exe save file stores the changeable database with
  the same type record (see `wolf_save.ksy`).

  The file is protected when its first byte is not `0x00`, and then does not
  match this schema. 2.0x files hide the magic behind a light obfuscation: undo
  it first, and the plain bytes follow this schema.
seq:
  - id: indicator
    contents: [0]
  - id: magic_head
    contents: [0x57, 0x00, 0x00, 0x4f, 0x4c]
    doc: '`W NUL NUL O L`.'
  - id: mode
    type: u1
    doc: '`0x55` for UTF-8 text, `0x00` for Shift-JIS.'
  - id: magic_tail
    contents: [0x46, 0x4d, 0x00]
    doc: '`F M NUL`.'
  - id: version
    type: u1
    doc: |
      Format version. `0xC4` means that the rest of the file is an LZ4
      envelope. Any other value means that the payload follows directly. The
      same byte closes the payload.
  - id: compressed
    type: lz4_envelope(version, is_utf8)
    if: is_compressed
  - id: plain
    type: payload(version, is_utf8)
    size-eos: true
    if: not is_compressed
instances:
  is_utf8:
    value: mode == 0x55
  is_compressed:
    value: version == 0xc4
  types:
    value: 'is_compressed ? compressed.payload.types : plain.types'
types:
  lz4_envelope:
    doc: |
      `dec_size`, `enc_size` and an LZ4 block of `enc_size` bytes that expands
      to `dec_size` bytes. The block is a raw LZ4 block, not an LZ4 frame.
      Kaitai has no built-in LZ4 support: provide a `wolf_lz4(dec_size)`
      processing routine that decompresses a raw LZ4 block to `dec_size` bytes.
    params:
      - id: version
        type: u1
      - id: is_utf8
        type: bool
    seq:
      - id: dec_size
        type: u4
        doc: Size of the payload once decompressed.
      - id: enc_size
        type: u4
        doc: Size of the compressed block that follows.
      - id: payload
        size: enc_size
        process: wolf_lz4(dec_size)
        type: payload(version, is_utf8)
  payload:
    params:
      - id: version
        type: u1
      - id: is_utf8
        type: bool
    seq:
      - id: type_count
        type: u4
      - id: types
        type: type_record(is_utf8)
        repeat: expr
        repeat-expr: type_count
      - id: footer
        type: u1
        valid:
          expr: _ == version
        doc: Repeats the version byte of the header.
  type_record:
    doc: |
      One database type (one table). The same record is stored for the
      changeable database inside a Game.exe save.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: separator
        contents: [0xfe, 0xff, 0xff, 0xff]
        doc: The 32-bit value `-2`.
      - id: unknown
        type: u4
        doc: |
          Not decoded. A save file writes it back unchanged. When it is
          `0x0001D4C0`, `unknown_text` follows.
      - id: field_count
        type: u4
      - id: unknown_text
        type: wolf_string(is_utf8)
        if: unknown == 0x0001d4c0
      - id: index_infos
        type: u4
        repeat: expr
        repeat-expr: field_count
        doc: One per field; see the format notes above.
      - id: row_count
        type: u4
      - id: rows
        type: row(tally.int_slots, tally.string_slots, is_utf8)
        repeat: expr
        repeat-expr: row_count
    instances:
      tally:
        pos: 0
        type: slot_tally(index_infos, 0)
        doc: "Counts the integer and string fields. Zero-width: it reads no bytes."
  slot_tally:
    doc: |
      Counts, without reading any bytes, how many entries of `infos`
      (from `at` on) are integer fields (1000 to 1999) and string fields
      (2000 to 2999). Kaitai has no array filter, so the count recurses
      along the list.
    params:
      - id: infos
        type: u4[]
      - id: at
        type: s4
    seq:
      - id: next
        type: slot_tally(infos, at + 1)
        if: at + 1 < infos.size
    instances:
      int_slots:
        value: '(infos.size > at and infos[at] >= 1000 and infos[at] < 2000 ? 1 : 0) + (at + 1 < infos.size ? next.int_slots.as<s4> : 0)'
      string_slots:
        value: '(infos.size > at and infos[at] >= 2000 and infos[at] < 3000 ? 1 : 0) + (at + 1 < infos.size ? next.string_slots.as<s4> : 0)'
  row:
    params:
      - id: int_count
        type: s4
      - id: string_count
        type: s4
      - id: is_utf8
        type: bool
    seq:
      - id: ints
        type: s4
        repeat: expr
        repeat-expr: int_count
        doc: One value per integer slot.
      - id: strings
        type: wolf_string(is_utf8)
        repeat: expr
        repeat-expr: string_count
        doc: One value per string slot.
