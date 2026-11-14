meta:
  id: basic_data
  title: WOLF RPG basic game data (Game.dat)
  file-extension: dat
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
  imports:
    - wolf_string
doc: |
  `Data/BasicData/Game.dat`: the game's engine configuration and the system
  strings and font names a game starts from. In a standard game this is the
  file that holds the window title, the default fonts, the tile size and the
  screen resolution.

  Where the rest of the "basic data" lives:

  - system variables, system strings of the system database and the sound
    lists are rows of `SysDatabase.dat` (see `database.ksy`);
  - the editor's map list is `MapTree.dat` (see `map_tree.ksy`);
  - tilesets are `TileSetData.dat` (see `tileset_data.ksy`).

  Two format generations exist.

  - 3.x files start with the readable magic below and carry a mode byte; mode
    `0x55` marks UTF-8 text, mode `0x00` Shift-JIS.
  - 2.0x files hide the magic behind a light obfuscation. Undo it first; the
    plain bytes then follow this schema. The footer byte is `0xC2` for 2.0x,
    `0xC3` for 2.1x and `0xC4` for 3.x.

  A file whose first byte is not `0x00` belongs to a protected game and does
  not match this schema.
seq:
  - id: indicator
    contents: [0]
    doc: Always zero in an unprotected file.
  - id: magic
    contents: [0x57, 0x00, 0x00, 0x4f, 0x4c, 0x00, 0x46, 0x4d]
    doc: '`W NUL NUL O L NUL F M`.'
  - id: mode
    type: u1
    doc: '`0x55` for UTF-8 text, anything else for Shift-JIS.'
  - id: settings_len
    type: u4
  - id: settings
    size: settings_len
    doc: |
      Engine settings, one byte each. Index 0 is the base font size, which is
      also the tile edge in pixels (16, 32 or 40); index 4 is the frame rate.
      Later bytes are newer settings and are not decoded.
  - id: string_count
    type: u4
  - id: strings
    type: wolf_string(is_utf8)
    repeat: expr
    repeat-expr: string_count
    doc: |
      The string table. Slot 0 is the window title, slot 1 a magic string,
      slot 2 binary data (not text), slot 3 the main font, slots 4 to 6 the
      three sub-fonts, slot 7 the default player graphic and slot 8 the title
      suffix. Games may carry more slots.
  - id: declared_size
    type: u4
    doc: Size of the file in bytes, not counting the indicator byte.
  - id: reserved
    type: u4
    doc: Not decoded.
  - id: word_count
    type: u4
  - id: words
    type: u2
    repeat: expr
    repeat-expr: word_count
    doc: |
      Configuration words. Word 16 is the screen width and word 17 the screen
      height. 2.0x files carry too few words, and the engine derives the
      screen from the tile size instead.
  - id: offset_a
    type: u4
    doc: Internal offset, not decoded.
  - id: offset_b
    type: u4
    doc: Internal offset, not decoded.
  - id: system_payload
    size: _io.size - _io.pos - 1
    doc: Engine system data between the offsets and the footer. Not decoded.
  - id: footer_byte
    type: u1
    valid:
      min: 0xc2
      max: 0xc4
instances:
  is_utf8:
    value: mode == 0x55
  tile_size:
    value: 'settings_len > 0 ? settings[0] : 16'
    doc: Tile edge in pixels; also the base font size.
  frames_per_second:
    value: 'settings_len > 4 ? settings[4] : 60'
  title:
    value: 'string_count > 0 ? strings[0].value : ""'
  resolution_width:
    value: 'word_count > 16 ? words[16] : (tile_size == 32 ? 640 : (tile_size == 40 ? 800 : 320))'
  resolution_height:
    value: 'word_count > 17 ? words[17] : (tile_size == 32 ? 480 : (tile_size == 40 ? 600 : 240))'
