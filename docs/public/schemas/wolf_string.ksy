meta:
  id: wolf_string
  title: WOLF RPG length-prefixed string
  file-extension: none
  license: MIT OR Apache-2.0
  endian: le
  ks-version: '0.10'
doc: |
  The string every WOLF RPG data file uses: a 32-bit byte length, then that
  many bytes of text. The length counts the trailing NUL terminator, so the
  empty string is stored as `01 00 00 00 00`, and a length of zero is also
  accepted.

  The encoding is not stored with the string. The file it sits in selects it:

  - files written by WOLF RPG Editor 2.x use Shift-JIS as Windows defines it
    (code page 932, IANA name `Windows-31J`), which has more characters than
    plain Shift-JIS: circled numbers, the roman numerals, `㈱` and so on.
    The schemas name it `CP932`. A runtime that does not know that name
    should use its alias for the same table (`Windows-31J` or `MS932`);
    plain `Shift_JIS` rejects real game text;
  - files written by 3.x and later set a mode byte of `0x55` in their header
    and use UTF-8.

  Callers pass that choice in as `is_utf8`.
params:
  - id: is_utf8
    type: bool
    doc: True when the enclosing file is UTF-8 (mode byte `0x55`), false for Shift-JIS.
seq:
  - id: len_bytes
    type: u4
    doc: Byte length of the text, NUL terminator included.
  - id: raw
    size: len_bytes
    doc: |
      The text bytes. They are decoded lazily, in `value`, so that a string
      with an invalid byte sequence (which real games contain) does not stop
      the parse of the file around it.
instances:
  text_with_nul:
    value: 'is_utf8 ? raw.to_s("UTF-8") : raw.to_s("CP932")'
    doc: The decoded bytes, terminator included.
  value:
    value: 'len_bytes > 0 and raw.last == 0 ? text_with_nul.substring(0, text_with_nul.length - 1) : text_with_nul'
    doc: The decoded text without its terminator.
