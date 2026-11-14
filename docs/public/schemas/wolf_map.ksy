meta:
  id: wolf_map
  title: WOLF RPG map (Map*.mps)
  file-extension: mps
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
  imports:
    - wolf_string
    - wolf_command
doc: |
  `Data/MapData/*.mps`: one map. A map holds its tile grid, in several layers,
  and the events placed on it. Each event has pages; a page has a graphic,
  start conditions, movement settings and a command list.

  Layout:

  1. A 25-byte header that is never compressed: ten zero bytes, `WOLFM` and a
     NUL, a 32-bit mode (`0x55` in the low byte for UTF-8 text, `0x00` for
     Shift-JIS), a 32-bit version and a marker byte.
  2. From version `0x65` the rest is an LZ4 envelope (`dec_size`, `enc_size`,
     a raw LZ4 block). Older versions store the payload directly.
  3. The payload: name, tileset ID, size, event count, the tile grid, the
     events, and a closing `0x66` byte.

  The tile grid is stored layer by layer, and each layer column by column: for
  every `x`, the tiles for `y = 0 ..< height`. Read tile `(x, y)` of layer `l`
  as `layers[l].columns[x].tiles[y]`. UTF-8 maps may omit the grid: it then
  starts with the word `-1` and holds no tiles.

  Version gates, as the parser applies them:

  - below `0x65`: the payload is stored directly;
  - from `0x65`: the payload sits in the LZ4 envelope;
  - below `0x67`: three layers, and event commands carry no footer;
  - from `0x67`: an explicit layer count, and every event command ends with
    the metadata block described in `wolf_command.ksy`.
seq:
  - id: header_prefix
    contents: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
  - id: magic
    contents: ['WOLFM', 0]
  - id: mode
    type: u4
    doc: Low byte `0x55` selects UTF-8 text; `0x00` selects Shift-JIS.
  - id: version
    type: u4
  - id: marker
    type: u1
    doc: Not decoded.
  - id: compressed
    type: lz4_envelope
    if: is_compressed
  - id: plain
    type: payload
    size-eos: true
    if: not is_compressed
instances:
  is_utf8:
    value: (mode & 0xff) == 0x55
  is_compressed:
    value: version >= 0x65
  has_explicit_layer_count:
    value: version >= 0x67
  has_command_footer:
    value: version >= 0x67
    doc: Whether each event command ends with a metadata block.
  body:
    value: 'is_compressed ? compressed.payload : plain'
enums:
  trigger:
    0: confirm_key
    1: autorun
    2: parallel_process
    3: player_touch
    4: event_touch
  move_type:
    0: none
    1: custom_route
    2: random
    3: toward_leader
types:
  lz4_envelope:
    doc: |
      `dec_size`, `enc_size` and an LZ4 block of `enc_size` bytes that expands
      to `dec_size` bytes. The block is a raw LZ4 block, not an LZ4 frame.
      Kaitai has no built-in LZ4 support: provide a `wolf_lz4(dec_size)`
      processing routine that decompresses a raw LZ4 block to `dec_size` bytes.
    seq:
      - id: dec_size
        type: u4
      - id: enc_size
        type: u4
      - id: payload
        size: enc_size
        process: wolf_lz4(dec_size)
        type: payload
  payload:
    seq:
      - id: name
        type: wolf_string(_root.is_utf8)
        doc: The map's name.
      - id: tileset_id
        type: u4
        doc: Index into the tilesets of `TileSetData.dat`.
      - id: width
        type: u4
        doc: Width in tiles.
      - id: height
        type: u4
        doc: Height in tiles.
      - id: event_count
        type: u4
      - id: reserved
        type: u4
        if: _root.has_explicit_layer_count
        doc: Not decoded.
      - id: stored_layer_count
        type: u4
        if: _root.has_explicit_layer_count
      - id: grid_omitted_marker
        type: s4
        if: _root.is_utf8 and first_word == -1
        doc: The word `-1`. Present only when the grid is omitted.
      - id: layers
        type: layer(width, height)
        repeat: expr
        repeat-expr: layer_count
        if: not grid_omitted
      - id: events
        type: map_event
        repeat: expr
        repeat-expr: event_count
      - id: footer
        contents: [0x66]
    instances:
      layer_count:
        value: '_root.has_explicit_layer_count ? stored_layer_count : 3'
        doc: Maps older than version `0x67` always have three layers.
      first_word:
        pos: _io.pos
        type: s4
        doc: The first word after the layer count, which UTF-8 maps use to say "no grid".
      grid_omitted:
        value: _root.is_utf8 and first_word == -1
  layer:
    doc: One tile layer, stored column by column.
    params:
      - id: width
        type: u4
      - id: height
        type: u4
    seq:
      - id: columns
        type: column(height)
        repeat: expr
        repeat-expr: width
  column:
    params:
      - id: height
        type: u4
    seq:
      - id: tiles
        type: u4
        repeat: expr
        repeat-expr: height
        doc: Tile IDs from the top of the column to the bottom.
  map_event:
    seq:
      - id: header_byte
        contents: [0x6f]
      - id: magic
        type: u4
        valid: 12345
      - id: id
        type: u4
        doc: Event ID, unique on the map. Events call each other by this number.
      - id: name
        type: wolf_string(_root.is_utf8)
      - id: x
        type: s4
        doc: Tile column.
      - id: y
        type: s4
        doc: Tile row.
      - id: page_count
        type: u4
      - id: pages_prefix
        type: u4
        valid: 0
      - id: pages
        type: event_page
        repeat: expr
        repeat-expr: page_count
      - id: footer
        contents: [0x70]
  event_page:
    doc: |
      One page of an event. The four extra start conditions (`condition_*`)
      each compare a variable to a value.
    seq:
      - id: header_byte
        contents: [0x79]
      - id: graphic_tile_id
        type: s4
        doc: Tile drawn as the event, or `-1` when the event uses `graphic_name` or shows nothing.
      - id: graphic_name
        type: wolf_string(_root.is_utf8)
        doc: Character sheet path, such as `CharaChip/Sprite.png`; empty for none.
      - id: direction
        type: u1
        doc: Facing, in numeric-keypad notation (2 down, 4 left, 6 right, 8 up).
      - id: frame
        type: u1
        doc: Animation frame the graphic starts on.
      - id: opacity
        type: u1
      - id: render_mode
        type: u1
      - id: trigger
        type: u1
        enum: trigger
        doc: What starts the page.
      - id: condition_operators
        size: 4
        doc: |
          One comparison operator per extra start condition. Not decoded
          (`0x20` is unused; `0x21` appears when a condition is set).
      - id: condition_variables
        type: s4
        repeat: expr
        repeat-expr: 4
        doc: Variable each extra condition compares.
      - id: condition_values
        type: s4
        repeat: expr
        repeat-expr: 4
        doc: Value each extra condition compares to.
      - id: animation_frequency
        type: u1
        doc: 0 to 6; `3` is the editor's "standard".
      - id: move_speed
        type: u1
        doc: 0 to 6; `3` is the editor's "standard".
      - id: move_frequency
        type: u1
        doc: 0 to 6; `3` is the editor's "standard".
      - id: move_type
        type: u1
        enum: move_type
      - id: flags
        type: u1
        doc: Option bits; see `has_*` below.
      - id: route_flags
        type: u1
        doc: Option bits of the custom route. Not decoded.
      - id: route
        type: wolf_command::route_command_list
        doc: The custom move route, used when `move_type` is `custom_route`.
      - id: command_count
        type: u4
      - id: commands
        type: wolf_command::event_command(_root.is_utf8, _root.has_command_footer)
        repeat: expr
        repeat-expr: command_count
      - id: settings_len
        type: u4
        valid:
          min: 3
        doc: Number of settings bytes that follow; never below 3.
      - id: shadow_graphic
        type: u1
      - id: contact_width
        type: u1
        doc: Contact range extension, in tiles.
      - id: contact_height
        type: u1
        doc: Contact range extension, in tiles.
      - id: extra_settings
        size: settings_len - 3
        doc: Settings added by newer editors. Not decoded.
      - id: footer
        contents: [0x7a]
    instances:
      idle_animation:
        value: (flags & 0x01) != 0
        doc: Steps in place while standing.
      walk_animation:
        value: (flags & 0x02) != 0
        doc: Steps while moving.
      fixed_direction:
        value: (flags & 0x04) != 0
      pass_through:
        value: (flags & 0x08) != 0
        doc: Characters walk through the event.
      above_characters:
        value: (flags & 0x10) != 0
      hitbox_one_tile:
        value: (flags & 0x20) != 0
      half_tile_up:
        value: (flags & 0x40) != 0
      half_tile_left:
        value: (flags & 0x80) != 0
      has_graphic:
        value: graphic_name.value.length > 0 or graphic_tile_id >= 0
