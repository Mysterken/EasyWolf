meta:
  id: wolf_save
  title: WOLF RPG save file (Save*.sav, System.sav)
  file-extension: sav
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
  imports:
    - wolf_string
    - database
doc: |
  A save file written by a WOLF RPG game (`Save/SaveData<nn>.sav`, and
  `Save/System.sav` for the game's own system save). This schema covers the
  container, the record at the start of the state, and the state stream as far
  as it is decoded. Fields that are not decoded are kept as opaque runs of a
  known size, so a reader can still walk the whole stream.

  ## Layers

  1. **Container.** A 20-byte header, then the body. The body is obfuscated;
     two container flavors exist (see `container_kind`).
  2. **Header record.** The first bytes of the unobfuscated payload: a
     delimiter byte, the game's title, and a *version magic* naming the
     engine build that wrote the save.
  3. **State stream.** The game state, laid out as the version magic says (see
     `state_layout`): map, system block, variables, hero and followers,
     pictures, and the changeable database.

  ## Processing routines

  Kaitai Struct cannot express the obfuscation, so this schema names three
  processing routines that a reader supplies. The reference implementation is
  `crates/wolf-parsers/src/save_cipher.rs` in the EasyWolf repository.

  - `wolf_save_v2(key0, key1, key2)`: undoes the 2.x body obfuscation.
    Afterwards the byte sum of the payload modulo 256 equals
    `header.v2_checksum`.
  - `wolf_save_v3(key0, key1, key2, swap_a, swap_b)`: undoes the 3.x
    obfuscation of the body, leaving `v3_envelope`. The 16-bit checksum of the
    expanded payload equals `header.v3_checksum`.
  - `wolf_lz4(dec_size)`: decompresses a raw LZ4 block (not an LZ4 frame).

  ## Text encoding

  The strings in a save use the game's text encoding, which the save does not
  record. The caller says which one with `is_utf8`; it is true when the game's
  data files carry mode byte `0x55` (see `basic_data.ksy`).

  ## Conventions

  `text16` is a 16-bit byte length and that many bytes; `text32` is a 32-bit
  byte length and that many bytes (`wolf_string`). Both lengths include the NUL
  terminator. `vec32` is a 32-bit count and that many 32-bit words. A *word* is
  a little-endian `s4`.

  Objects in the stream have no tags and no lengths: a reader must know the
  layout, and every field is read in order. A wrong layout choice shows as a
  failed `valid` check soon after.
params:
  - id: is_utf8
    type: bool
    doc: True when the game's text is UTF-8, false for Shift-JIS.
seq:
  - id: header
    type: container_header
  - id: v2_payload
    size-eos: true
    process: wolf_save_v2(header.key0, header.key3, header.key9)
    type: state_payload(is_utf8)
    if: kind == container_kind::v2
  - id: v3_envelope
    size-eos: true
    process: wolf_save_v3(header.key0, header.key1, header.key5, header.swap_a, header.swap_b)
    type: v3_envelope(is_utf8)
    if: kind == container_kind::v3_lz4
instances:
  kind:
    value: |
      header.flag == 0 or header.mode == 0
        ? container_kind::v2
        : (header.flag == 0x55 and header.mode == 3
          ? container_kind::v3_lz4
          : container_kind::unsupported)
  payload:
    value: 'kind == container_kind::v2 ? v2_payload : v3_envelope.payload'
    doc: The unobfuscated payload, whichever container held it.
enums:
  container_kind:
    0:
      id: v2
      doc: |
        WOLF 2.x container: header byte 6 (`flag`) or byte 8 (`mode`) is zero.
        The body is obfuscated, not compressed.
    1:
      id: v3_lz4
      doc: |
        WOLF 3.x container: `flag` is `0x55` and `mode` is `3`. The body is
        obfuscated and holds an LZ4 block behind two sizes.
    2:
      id: unsupported
      doc: Any other combination. This schema does not describe it.
  state_layout:
    0x7d:
      id: v200
      doc: |
        A WOLF 2 build (version magic `0x7B`, `0x7D` or `0x80`). No header
        maps, the map events inside the map record, the party after the
        variable store, an older and shorter character record, and no record
        list.
    0x9b:
      id: v300_utf8
      doc: |
        An early 3.x build with UTF-8 text (version magic `0x9B`). No event
        tail after a map event, and no getter words or trailing flag in a
        character.
    0x9e:
      id: v224
      doc: Version magic `0x9E`.
    0xa0:
      id: v300
      doc: |
        A later 3.x build (version magic `0x9F` or `0xA0`). The system block
        holds one more word, and picture text uses a 32-bit length.
types:
  container_header:
    doc: |
      The 20 bytes in front of every body. Several bytes are keys of the
      obfuscation, and the bytes between them are noise. A writer fills the
      unused bytes with random values; a reader ignores them.

      | Byte | Field        | 2.x                  | 3.x                          |
      |------|--------------|----------------------|------------------------------|
      | 0    | `key0`       | key                  | key                          |
      | 1    | `key1`       | noise                | key                          |
      | 2    | `v2_checksum`| byte sum of payload  | noise                        |
      | 3    | `key3`       | key                  | noise                        |
      | 4    | `checksum_hi`| noise                | checksum, high byte          |
      | 5    | `key5`       | noise                | key                          |
      | 6    | `flag`       | `0x00`               | `0x55`                       |
      | 7    | `checksum_lo`| noise                | checksum, low byte           |
      | 8    | `mode`       | `0x00`               | `3` (LZ4)                    |
      | 9    | `key9`       | key                  | checksum salt                |
      | 11   | `swap_a`     | noise                | picks the first swapped span |
      | 14   | `swap_b`     | noise                | picks the second swapped span|
    seq:
      - id: key0
        type: u1
      - id: key1
        type: u1
      - id: v2_checksum
        type: u1
      - id: key3
        type: u1
      - id: checksum_hi
        type: u1
      - id: key5
        type: u1
      - id: flag
        type: u1
      - id: checksum_lo
        type: u1
      - id: mode
        type: u1
      - id: key9
        type: u1
      - id: noise10
        type: u1
      - id: swap_a
        type: u1
      - id: noise12
        size: 2
      - id: swap_b
        type: u1
      - id: noise15
        size: 5
    instances:
      v3_checksum:
        value: (checksum_hi << 8) | checksum_lo
        doc: 16-bit checksum of the expanded payload of a 3.x save.
  v3_envelope:
    doc: Body of a 3.x save, after the obfuscation is undone.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: dec_size
        type: u4
        doc: Size of the payload once decompressed.
      - id: enc_size
        type: u4
        doc: Size of the LZ4 block that follows. It runs to the end of the file.
      - id: payload
        size: enc_size
        process: wolf_lz4(dec_size)
        type: state_payload(is_utf8)
  state_payload:
    doc: |
      The unobfuscated payload: the header record and the state stream. The
      stream runs to the last byte of the payload.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: header
        type: header_record
      - id: stream
        type: state_stream(layout_code, is_utf8)
    instances:
      layout_code:
        value: |
          header.version_magic == 0x7b or header.version_magic == 0x7d or header.version_magic == 0x80
            ? 0x7d
            : (header.version_magic == 0x9b
              ? 0x9b
              : (header.version_magic == 0x9e
                ? 0x9e
                : 0xa0))
        doc: |
          The numeric value of the layout (see `state_layout`), which the
          records below take as their `layout` parameter.
      layout:
        value: layout_code
        enum: state_layout
  header_record:
    doc: The record at the start of every payload.
    seq:
      - id: delimiter
        contents: [0x19]
      - id: title_len
        type: u2
        doc: Byte length of the title, NUL terminator included.
      - id: title_raw
        size: title_len
        doc: The game's title, always stored as Shift-JIS (CP932).
      - id: version_magic
        type: u2
        valid:
          any-of: [0x7b, 0x7d, 0x80, 0x9b, 0x9e, 0x9f, 0xa0]
        doc: |
          Names the engine build that wrote the save, and so the layout of the
          state stream: `0x7B`, `0x7D`, `0x80` (2.x); `0x9B` (early 3.x,
          UTF-8); `0x9E`; `0x9F`, `0xA0` (later 3.x).
    instances:
      title:
        value: 'title_len > 0 and title_raw.last == 0 ? title_raw.to_s("CP932").substring(0, title_raw.to_s("CP932").length - 1) : title_raw.to_s("CP932")'
        doc: The title as text, without its terminator.
  state_stream:
    doc: |
      The game state, in the order the layout gives.

      Layouts other than `v200`: header maps, map record, system block,
      variable block, hero, followers, hero tail, pictures, record list, the
      `0x6F` marker, the changeable database, a closing zero and the trailer.

      Layout `v200`: map record (events inside), system record, variable
      block, hero, followers, hero tail, pictures, the `0x6F` marker, the
      changeable database, a closing zero and the trailer. It has no header
      maps, no pair list and no record list.
    params:
      - id: layout
        type: u2
      - id: is_utf8
        type: bool
    seq:
      - id: header_maps
        type: header_maps(is_utf8)
        if: layout != 0x7d
      - id: v200_map
        type: v200_map_record(is_utf8)
        if: layout == 0x7d
      - id: map
        type: map_record(layout, is_utf8)
        if: layout != 0x7d
      - id: v200_system
        type: v200_system_record(is_utf8)
        if: layout == 0x7d
      - id: system
        type: system_block(layout, is_utf8)
        if: layout != 0x7d
      - id: variables
        type: variable_block(layout, is_utf8)
      - id: hero
        type: character(layout, is_utf8)
        if: layout != 0x7d
        doc: The hero. Its `id` is `-2`.
      - id: v200_hero
        type: v200_character(is_utf8)
        if: layout == 0x7d
        doc: The hero of a `v200` stream. Its `id` is `-2`.
      - id: follower_count
        type: u4
      - id: followers
        type: character(layout, is_utf8)
        repeat: expr
        repeat-expr: follower_count
        if: layout != 0x7d
        doc: Follower `n` has `id` `-3 - n`.
      - id: v200_followers
        type: v200_character(is_utf8)
        repeat: expr
        repeat-expr: follower_count
        if: layout == 0x7d
        doc: The followers of a `v200` stream; follower `n` has `id` `-3 - n`.
      - id: hero_tail_flags
        size: 2
        doc: Not decoded.
      - id: hero_tail_vector
        type: vec32
        doc: Not decoded.
      - id: pair_list
        type: pair_list
        if: layout != 0x7d
        doc: Not decoded; eight bytes per entry.
      - id: picture_count
        type: s2
      - id: pictures
        type: picture(layout, is_utf8)
        repeat: expr
        repeat-expr: picture_count
      - id: record_list
        type: record_list(is_utf8)
        if: layout != 0x7d
        doc: Empty in every save seen.
      - id: tail_marker
        contents: [0x6f]
      - id: changeable_database_count
        type: u4
      - id: changeable_database
        type: database::type_record(is_utf8)
        repeat: expr
        repeat-expr: changeable_database_count
        doc: |
          The changeable database, one type record per type, in the layout of
          `CDataBase.dat` (see `database.ksy`).
      - id: closing_zero
        contents: [0]
      - id: trailer
        size-eos: true
        doc: One byte, `0x19`, in every save seen.
  vec32:
    seq:
      - id: count
        type: u4
      - id: words
        type: s4
        repeat: expr
        repeat-expr: count
  short_string:
    doc: '`text16`: a 16-bit byte length and that many bytes, NUL terminator included.'
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: len_bytes
        type: u2
      - id: raw
        size: len_bytes
        doc: The text bytes, decoded lazily in `value` (see `wolf_string.ksy`).
    instances:
      text_with_nul:
        value: 'is_utf8 ? raw.to_s("UTF-8") : raw.to_s("CP932")'
      value:
        value: 'len_bytes > 0 and raw.last == 0 ? text_with_nul.substring(0, text_with_nul.length - 1) : text_with_nul'
  opaque_records:
    doc: A 32-bit count, then that many records of `record_size` bytes. Not decoded.
    params:
      - id: record_size
        type: u4
    seq:
      - id: count
        type: u4
      - id: data
        size: count * record_size
  pair_list:
    seq:
      - id: entries
        type: opaque_records(8)
  string_list:
    doc: A 32-bit count, then that many `text32` strings.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: count
        type: u4
      - id: items
        type: wolf_string(is_utf8)
        repeat: expr
        repeat-expr: count
  record_list:
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: count
        type: u4
      - id: entries
        type: record_list_entry(is_utf8)
        repeat: expr
        repeat-expr: count
  record_list_entry:
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: name
        type: wolf_string(is_utf8)
      - id: words
        type: s4
        repeat: expr
        repeat-expr: 3
  header_maps:
    doc: |
      Two keyed maps that open the stream of every layout but `v200`. The
      first is keyed by a number, the second by a name. Every entry holds
      groups of words.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: by_key_count
        type: u4
      - id: by_key
        type: keyed_entry(false, is_utf8)
        repeat: expr
        repeat-expr: by_key_count
      - id: by_name_count
        type: u4
      - id: by_name
        type: keyed_entry(true, is_utf8)
        repeat: expr
        repeat-expr: by_name_count
  keyed_entry:
    params:
      - id: named
        type: bool
      - id: is_utf8
        type: bool
    seq:
      - id: key_number
        type: u4
        if: not named
      - id: key_name
        type: wolf_string(is_utf8)
        if: named
      - id: group_count
        type: u2
      - id: groups
        type: word_group
        repeat: expr
        repeat-expr: group_count
  word_group:
    seq:
      - id: count
        type: u2
      - id: words
        type: s4
        repeat: expr
        repeat-expr: count
  map_record:
    doc: |
      The map the player is on. The tile grid may be left out: the word `-1`
      then stands in its place (`grid_omitted`).
    params:
      - id: layout
        type: u2
      - id: is_utf8
        type: bool
    seq:
      - id: map_id
        type: s4
        doc: ID of the map, `-1` in `System.sav`.
      - id: camera_x
        type: s4
      - id: camera_y
        type: s4
      - id: width
        type: u4
      - id: height
        type: u4
      - id: layer_count
        type: u4
      - id: grid_marker
        type: s4
        if: grid_omitted
      - id: tiles
        type: s4
        repeat: expr
        repeat-expr: width * height * layer_count
        if: not grid_omitted
        doc: Tile IDs of every layer, layer after layer.
      - id: base_chip
        type: wolf_string(is_utf8)
        doc: Path of the base tile sheet.
      - id: auto_tile_chips
        type: wolf_string(is_utf8)
        repeat: expr
        repeat-expr: 31
      - id: tag_table
        type: vec32
        doc: One tag number per tile.
      - id: event_count
        type: u4
      - id: events
        type: map_event_state(layout, is_utf8)
        repeat: expr
        repeat-expr: event_count
      - id: tail_words
        size: 44
        doc: Eleven words. Not decoded.
      - id: tail_vector
        type: vec32
        doc: Not decoded.
    instances:
      first_word:
        pos: _io.pos
        type: s4
      grid_omitted:
        value: first_word == -1
  map_event_state:
    params:
      - id: layout
        type: u2
      - id: is_utf8
        type: bool
    seq:
      - id: character
        type: character(layout, is_utf8)
      - id: tail_flag
        type: u1
        if: has_tail
      - id: tail_text
        type: short_string(is_utf8)
        if: has_tail and tail_flag != 0
    instances:
      has_tail:
        value: layout == 0x9e or layout == 0xa0
        doc: Builds `v224` and later write a flag and a string after each map event.
  v200_map_record:
    doc: |
      The map record of a `v200` stream. It stores the width and the height
      only (three layers), never omits the grid, has 15 auto-tile chips, and
      holds the map events as shorter `v200` character records.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: map_id
        type: s4
      - id: camera_x
        type: s4
      - id: camera_y
        type: s4
      - id: width
        type: u4
      - id: height
        type: u4
      - id: tiles
        type: s4
        repeat: expr
        repeat-expr: width * height * 3
      - id: base_chip
        type: wolf_string(is_utf8)
      - id: auto_tile_chips
        type: wolf_string(is_utf8)
        repeat: expr
        repeat-expr: 15
      - id: tag_table
        type: vec32
      - id: event_count
        type: u4
      - id: events
        type: v200_character(is_utf8)
        repeat: expr
        repeat-expr: event_count
      - id: tail_words
        size: 44
        doc: Eleven words. Not decoded.
      - id: tail_vector
        type: vec32
  move_route:
    doc: Six flag bytes and a list of route commands.
    seq:
      - id: flags
        size: 6
      - id: command_count
        type: u4
      - id: commands
        type: move_route_command
        repeat: expr
        repeat-expr: command_count
  move_route_command:
    seq:
      - id: id
        type: u1
      - id: arg_count
        type: u1
      - id: args
        type: s4
        repeat: expr
        repeat-expr: arg_count
      - id: text_len
        type: u1
      - id: text
        size: text_len
        doc: A short string. Not decoded.
  character:
    doc: |
      A character object: a map event, the hero (`id` `-2`) or a follower (`id`
      `-3`, `-4`, and so on). The `v200` layout uses `v200_character`.

      Builds `v224` and `v300` ("extended" layouts) store two getter words
      after the first run, and a trailing flag; `v300_utf8` stores neither.
      The runs named `run_*` are not decoded; the number in the name is the
      size in bytes.
    params:
      - id: layout
        type: u2
      - id: is_utf8
        type: bool
    seq:
      - id: id
        type: s4
      - id: half_tile_x
        type: s4
        doc: Position in half tiles.
      - id: half_tile_y
        type: s4
      - id: run_5
        size: 5
      - id: getters_8
        size: 8
        if: extended
      - id: run_4_tile
        size: 4
      - id: graphic
        type: short_string(is_utf8)
        doc: Character sheet path.
      - id: run_4_opacity
        size: 4
      - id: direction
        type: s2
      - id: run_4_pattern
        size: 4
      - id: route_a
        type: move_route
      - id: route_b
        type: move_route
      - id: run_15_counters
        size: 15
        doc: Movement counters, among them the index of the route command to run next.
      - id: vector_a
        type: vec32
      - id: run_34
        size: 34
      - id: string_count
        type: s2
        doc: A negative count means none.
      - id: strings
        type: keyed_text(is_utf8)
        repeat: expr
        repeat-expr: 'string_count > 0 ? string_count : 0'
      - id: run_21
        size: 21
      - id: int_map_count
        type: s4
        valid: 4
        doc: Always `4`.
      - id: int_maps
        type: opaque_records(8)
        repeat: expr
        repeat-expr: 4
        doc: Four integer maps of (key, value), eight bytes per entry.
      - id: run_4_tail
        size: 4
      - id: kind
        type: s4
        doc: '`1` adds the six interpreter words below.'
      - id: interpreter_words
        size: 24
        if: kind == 1
        doc: Page and interpreter position of the owning event. Not decoded.
      - id: run_4_last
        size: 4
      - id: trailing_flag
        type: u1
        if: extended
      - id: trailing_words
        size: 32
        if: extended and trailing_flag != 0
    instances:
      extended:
        value: layout == 0x9e or layout == 0xa0
  keyed_text:
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: key
        size: 4
      - id: text
        type: short_string(is_utf8)
  v200_character:
    doc: |
      A character of the `v200` layout: shorter than the later layouts, and
      without the string table, integer maps, kind and trailing flag.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: id
        type: s4
      - id: half_tile_x
        type: s4
      - id: half_tile_y
        type: s4
      - id: run_5
        size: 5
      - id: run_4_tile
        size: 4
      - id: graphic
        type: short_string(is_utf8)
      - id: run_4_opacity
        size: 4
      - id: direction
        type: s2
      - id: run_4_pattern
        size: 4
      - id: route_a
        type: move_route
      - id: route_b
        type: move_route
      - id: run_15_counters
        size: 15
      - id: vector_a
        type: vec32
      - id: run_22_tail
        size: 22
  v200_system_record:
    doc: |
      The system record of a `v200` stream: fixed runs, strings and vectors,
      none decoded. The sizes are those of each run.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: run_130
        size: 130
      - id: run_53
        size: 53
      - id: strings
        type: string_list(is_utf8)
      - id: vector_a
        type: vec32
      - id: run_46
        size: 46
      - id: text_a
        type: short_string(is_utf8)
      - id: text_b
        type: short_string(is_utf8)
      - id: words_4
        size: 16
      - id: group_a
        type: text_and_words(is_utf8)
      - id: group_b
        type: text_and_words(is_utf8)
      - id: text_c
        type: short_string(is_utf8)
      - id: text_d
        type: short_string(is_utf8)
      - id: run_2
        size: 2
      - id: text_e
        type: short_string(is_utf8)
      - id: text_f
        type: short_string(is_utf8)
      - id: text_g
        type: short_string(is_utf8)
      - id: words_3
        size: 12
  text_and_words:
    doc: A `text16` string and three words.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: text
        type: short_string(is_utf8)
      - id: words
        size: 12
  system_block:
    doc: |
      The system block of every layout but `v200`: window, font and message
      settings, strings, the play time, the current music and the level of
      each sound channel, and permission tables. Only the fields named below
      are decoded; each `*_words` or `run_*` field is a run of that many
      bytes.
    params:
      - id: layout
        type: u2
      - id: is_utf8
        type: bool
    seq:
      - id: run_2_a
        size: 2
      - id: play_time
        type: s4
        doc: Play time in whole seconds.
      - id: run_8
        size: 8
      - id: records_a
        type: opaque_records(8)
        doc: Records of (key, value).
      - id: window_words
        size: 44
      - id: run_32
        size: 32
      - id: font_words
        size: 36
      - id: message_words
        size: 32
      - id: run_21
        size: 21
      - id: strings_a
        type: string_list(is_utf8)
      - id: vector_a
        type: vec32
      - id: run_44
        size: 44
      - id: run_2_b
        size: 2
      - id: text_a
        type: short_string(is_utf8)
      - id: text_b
        type: short_string(is_utf8)
      - id: play_frames
        type: s4
        doc: Frames played, the finer counter that goes with `play_time`.
      - id: run_12
        size: 12
      - id: current_bgm
        type: short_string(is_utf8)
        doc: Path of the music that is playing.
      - id: bgm_levels
        size: 16
        doc: Four words, the music levels.
      - id: keyed_texts
        type: keyed_text_list(is_utf8)
      - id: text_c
        type: short_string(is_utf8)
      - id: text_d
        type: short_string(is_utf8)
      - id: run_2_c
        size: 2
      - id: text_e
        type: short_string(is_utf8)
      - id: text_f
        type: short_string(is_utf8)
      - id: text_g
        type: short_string(is_utf8)
      - id: run_52
        size: 52
      - id: run_2_d
        size: 2
      - id: run_128
        size: 128
      - id: text_h
        type: wolf_string(is_utf8)
      - id: strings_b
        type: string_list(is_utf8)
      - id: run_14
        size: 14
      - id: permission_table
        size: 256
        doc: Not decoded.
      - id: run_6
        size: 6
      - id: string_sets
        type: string_set_list(is_utf8)
      - id: string_pairs
        type: string_pair_list(is_utf8)
      - id: run_12_b
        size: 12
      - id: extra_word
        size: 4
        if: layout == 0xa0
        doc: Present in `v300` only.
      - id: vector_b
        type: vec32
  keyed_text_list:
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: count
        type: u4
      - id: entries
        type: keyed_text_words(is_utf8)
        repeat: expr
        repeat-expr: count
  keyed_text_words:
    doc: A key, a `text16` string and four words.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: key
        size: 4
      - id: text
        type: short_string(is_utf8)
      - id: words
        size: 16
  string_set_list:
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: count
        type: u4
      - id: sets
        type: string_list(is_utf8)
        repeat: expr
        repeat-expr: count
  string_pair_list:
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: count
        type: u4
      - id: pairs
        type: string_pair(is_utf8)
        repeat: expr
        repeat-expr: count
  string_pair:
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: first
        type: wolf_string(is_utf8)
      - id: second
        type: wolf_string(is_utf8)
  variable_block:
    doc: |
      Every variable the game stores. Variable numbers follow the engine's
      ranges: map-event self variables from 1100000, common-event self
      variables from 1600000, normal variables `V[n]` from 2000000 and string
      variables `S[n]` from 3000000. The `banks` hold the normal and database
      variables in the order the engine allocates them.

      The `v200` store ends after the common-event strings.
    params:
      - id: layout
        type: u2
      - id: is_utf8
        type: bool
    seq:
      - id: random_state
        type: s4
        doc: The random generator's state when the game was saved. A load puts it back.
      - id: map_self_count
        type: u4
      - id: map_selves
        type: self_variable_map
        repeat: expr
        repeat-expr: map_self_count
        doc: Per map, per event, the event's self variables.
      - id: bank_count
        type: u4
      - id: banks
        type: vec32
        repeat: expr
        repeat-expr: bank_count
      - id: string_count
        type: u4
      - id: strings
        type: wolf_string(is_utf8)
        repeat: expr
        repeat-expr: string_count
        doc: The string variables.
      - id: common_int_count
        type: u4
      - id: common_ints
        type: byte_counted_words
        repeat: expr
        repeat-expr: common_int_count
        doc: Per common event, its integer self variables.
      - id: common_string_count
        type: u4
      - id: common_strings
        type: byte_counted_strings(is_utf8)
        repeat: expr
        repeat-expr: common_string_count
        doc: Per common event, its string self variables.
      - id: keyed_count
        type: u4
        if: layout != 0x7d
      - id: keyed
        type: keyed_flag
        repeat: expr
        repeat-expr: keyed_count
        if: layout != 0x7d
  self_variable_map:
    seq:
      - id: event_count
        type: u4
      - id: events
        type: byte_counted_words
        repeat: expr
        repeat-expr: event_count
  byte_counted_words:
    doc: An 8-bit count and that many words.
    seq:
      - id: count
        type: u1
      - id: words
        type: s4
        repeat: expr
        repeat-expr: count
  byte_counted_strings:
    doc: An 8-bit count and that many `text32` strings.
    params:
      - id: is_utf8
        type: bool
    seq:
      - id: count
        type: u1
      - id: items
        type: wolf_string(is_utf8)
        repeat: expr
        repeat-expr: count
  keyed_flag:
    seq:
      - id: key
        type: s4
      - id: flag
        type: u1
  picture:
    doc: |
      One picture on the screen. The `v200` layout stores the text and then a
      fixed 275-byte run. Later layouts store the fields below; `v300` writes
      the picture text with a 32-bit length, the others with a 16-bit length,
      and `v300_utf8` has no trailing flag.
    params:
      - id: layout
        type: u2
      - id: is_utf8
        type: bool
    seq:
      - id: id
        type: s4
        doc: The picture number.
      - id: run_4
        size: 4
      - id: is_text
        type: u1
      - id: is_window
        type: u1
      - id: text_short
        type: short_string(is_utf8)
        if: layout != 0xa0
      - id: text_long
        type: wolf_string(is_utf8)
        if: layout == 0xa0
      - id: v200_rest
        size: 275
        if: layout == 0x7d
        doc: Not decoded.
      - id: body
        type: picture_body(layout)
        if: layout != 0x7d
  picture_body:
    params:
      - id: layout
        type: u2
    seq:
      - id: position
        type: s4
        repeat: expr
        repeat-expr: 4
      - id: window_width
        type: s4
      - id: window_height
        type: s4
      - id: pattern
        type: s4
      - id: opacity
        type: s4
      - id: opacity_start
        type: s4
      - id: word_a
        type: s4
      - id: frames_remaining
        type: s4
      - id: duration
        type: s4
      - id: zoom
        type: s4
        repeat: expr
        repeat-expr: 4
      - id: angle
        type: s4
      - id: angle_start
        type: s4
      - id: run_96_effects
        size: 96
        doc: Effect and color words. Not decoded.
      - id: run_2
        size: 2
      - id: transform
        type: u1
      - id: corners
        type: s4
        repeat: expr
        repeat-expr: 16
      - id: run_200_effects
        size: 200
        doc: Effect and shape words. Not decoded.
      - id: vector_group_count
        type: u4
      - id: vector_groups
        type: vec32
        repeat: expr
        repeat-expr: vector_group_count
      - id: run_28
        size: 28
      - id: z_order
        type: s4
      - id: run_4_tail
        size: 4
      - id: trailing_flag
        type: u1
        if: layout != 0x9b
      - id: trailing_words
        size: 52
        if: layout != 0x9b and trailing_flag != 0
