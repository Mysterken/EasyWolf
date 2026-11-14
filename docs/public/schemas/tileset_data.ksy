meta:
  id: tileset_data
  title: WOLF RPG tilesets (TileSetData.dat)
  file-extension: dat
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
  imports:
    - wolf_string
doc: |
  `Data/BasicData/TileSetData.dat`: the tilesets maps are drawn with. A map
  names its tileset by index (`tileset_id` in `wolf_map.ksy`).

  Each tileset gives the base tile sheet, the auto-tile sheets, one tag number
  per tile and one passability word per tile. A tile is a position in the base
  sheet; tile `n` of the map's tile grid reads entry `n` of both lists.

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
      Format version. From `0xD2` (210) a tileset lists 31 auto-tile sheets; an
      older file lists 15.
  - id: tileset_count
    type: u4
  - id: tilesets
    type: tileset
    repeat: expr
    repeat-expr: tileset_count
  - id: footer
    contents: [0xcf]
instances:
  is_utf8:
    value: mode == 0x55
  auto_tile_count:
    value: 'version >= 210 ? 31 : 15'
types:
  tileset:
    seq:
      - id: name
        type: wolf_string(_root.is_utf8)
      - id: base_tile_sheet
        type: wolf_string(_root.is_utf8)
        doc: Path of the base tile sheet, such as `MapChip/base.png`.
      - id: auto_tile_sheets
        type: wolf_string(_root.is_utf8)
        repeat: expr
        repeat-expr: _root.auto_tile_count
        doc: Paths of the auto-tile sheets; an empty string leaves a slot unused.
      - id: tag_separator
        contents: [0xff]
      - id: tag_count
        type: u4
      - id: tag_numbers
        type: u1
        repeat: expr
        repeat-expr: tag_count
        doc: One tag number per tile, the number the editor's tag setting holds.
      - id: passability_separator
        contents: [0xff]
      - id: passability_count
        type: u4
      - id: passability
        type: passability_flags
        repeat: expr
        repeat-expr: passability_count
        doc: One word per tile. A tile beyond the list blocks every direction.
  passability_flags:
    doc: |
      Passability and attributes of one tile. The low four bits block movement
      into or out of the tile in one direction each (set means blocked); the
      other bits are tile attributes.
    seq:
      - id: raw
        type: u4
    instances:
      blocks_down:
        value: (raw & 0x01) != 0
      blocks_left:
        value: (raw & 0x02) != 0
      blocks_right:
        value: (raw & 0x04) != 0
      blocks_up:
        value: (raw & 0x08) != 0
      drawn_above_characters:
        value: (raw & 0x10) != 0
        doc: The editor's star attribute. Characters walk behind the tile.
      quarter_tile:
        value: (raw & 0x20) != 0
      half_submerged:
        value: (raw & 0x40) != 0
        doc: |
          The editor's square attribute. A character standing on the tile is
          half a tile semi-transparent at the feet.
      counter:
        value: (raw & 0x80) != 0
        doc: The player can talk to an event across this tile.
      triangle_above:
        value: (raw & 0x100) != 0
        doc: |
          The editor's triangle attribute. The tile hides characters that
          stand on its row or behind it, but not those in front. A tile with
          both the star and the triangle attribute is a star.
      match_layer_below:
        value: (raw & 0x200) != 0
        doc: Takes its passability from the layer below.
      down_arrow:
        value: (raw & 0x4000) != 0
      bush:
        value: (raw & 0x8000) != 0
