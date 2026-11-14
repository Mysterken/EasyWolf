meta:
  id: database_project
  title: WOLF RPG database schema (DataBase.project, CDataBase.project, SysDatabase.project)
  file-extension: project
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
  imports:
    - wolf_string
doc: |
  The names half of a WOLF RPG database: type names, field names, row names
  and the kind of every field. The values are in the matching `.dat` file
  (see `database.ksy`).

  The file has no header, no magic and no mode byte. Its text encoding is that
  of the `.dat` beside it, so a reader opens the `.dat` first and passes its
  `is_utf8` here.

  Fields are listed by position. For field `i` of a type, `field_kinds[i]`,
  `unknown_text[i]`, `string_args[i]`, `int_args[i]` and `defaults[i]` describe
  it, and any of those lists may be shorter than `field_names`; a missing
  entry means the default (zero, empty).
params:
  - id: is_utf8
    type: bool
    doc: Encoding of the matching `.dat`; true for UTF-8, false for Shift-JIS.
seq:
  - id: type_count
    type: u4
  - id: types
    type: type_schema
    repeat: expr
    repeat-expr: type_count
types:
  type_schema:
    seq:
      - id: name
        type: wolf_string(_root.is_utf8)
      - id: field_count
        type: u4
      - id: field_names
        type: wolf_string(_root.is_utf8)
        repeat: expr
        repeat-expr: field_count
      - id: row_count
        type: u4
      - id: row_names
        type: wolf_string(_root.is_utf8)
        repeat: expr
        repeat-expr: row_count
        doc: One name per row; row `n` of the `.dat` carries the name `row_names[n]`.
      - id: description
        type: wolf_string(_root.is_utf8)
      - id: field_kind_count
        type: u4
      - id: field_kinds
        type: u1
        repeat: expr
        repeat-expr: field_kind_count
        doc: |
          One kind byte per field, in the editor's own numbering. The values
          are not decoded here. Whether a field is stored as an integer or as
          a string is not derived from this byte; the `.dat` says so in its
          index infos.
      - id: unknown_text_count
        type: u4
      - id: unknown_text
        type: wolf_string(_root.is_utf8)
        repeat: expr
        repeat-expr: unknown_text_count
        doc: Not decoded.
      - id: string_args_count
        type: u4
      - id: string_args
        type: string_list
        repeat: expr
        repeat-expr: string_args_count
        doc: Per field, the editor's string arguments. Not decoded further.
      - id: int_args_count
        type: u4
      - id: int_args
        type: int_list
        repeat: expr
        repeat-expr: int_args_count
        doc: Per field, the editor's integer arguments. Not decoded further.
      - id: default_count
        type: u4
      - id: defaults
        type: u4
        repeat: expr
        repeat-expr: default_count
        doc: Per field, the default value a new row starts with.
  string_list:
    seq:
      - id: count
        type: u4
      - id: items
        type: wolf_string(_root.is_utf8)
        repeat: expr
        repeat-expr: count
  int_list:
    seq:
      - id: count
        type: u4
      - id: items
        type: u4
        repeat: expr
        repeat-expr: count
