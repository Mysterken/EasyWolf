#!/usr/bin/env python3
"""Write the two blank test projects under crates/wolf-parsers/tests/fixtures.

Every byte comes from this script: the file layouts follow the format
references in docs/public/reference and the parsers in crates/wolf-parsers,
and the titles, names and values are EasyWolf's own. Nothing is read from an
editor installation or from a game.

`blank_project` is a 3.x project (UTF-8, LZ4-compressed where the engine
allows it). `v224_blank_project` is a 2.24 project (Shift-JIS, uncompressed).

    python tools/build_fixtures.py            # rewrite the fixtures
    python tools/build_fixtures.py --check    # fail if they are out of date
"""

from __future__ import annotations

import argparse
import struct
import sys
from dataclasses import dataclass
from pathlib import Path

FIXTURES = Path(__file__).resolve().parent.parent / "crates" / "wolf-parsers" / "tests" / "fixtures"

WIDTH, HEIGHT = 20, 15
LAYERS = 3
TILE_SIZE = 16
SCREEN = (320, 240)
# The word a project stores when it follows the newest engine behaviour.
LATEST_VERSION_WORD = 10_000


@dataclass(frozen=True)
class Era:
    """The choices that differ between the two projects."""

    folder: str
    encoding: str
    mode_byte: int
    title: str
    map_file: str
    database_version: int
    common_event_version: int
    common_event_footer: int
    map_version: int
    tileset_version: int
    autotiles: int
    tilesets: tuple[str, ...]
    game_dat_footer: int
    system_strings: int
    system_variables: int
    spare_rows: tuple[int, ...]
    settings_len: int
    saved_editor_version: int


V3 = Era(
    folder="blank_project",
    encoding="utf-8",
    mode_byte=0x55,
    title="EasyWolf Blank Project",
    map_file="Courtyard.mps",
    database_version=0xC4,
    common_event_version=0x93,
    common_event_footer=0x92,
    map_version=0x67,
    tileset_version=0xD3,
    autotiles=31,
    tilesets=("Courtyard", "Indoors", "Outdoors"),
    game_dat_footer=0xC4,
    system_strings=90,
    system_variables=170,
    spare_rows=(10, 10, 1, 1, 1, 1, 1, 1, 1, 1),
    settings_len=41,
    saved_editor_version=369,
)

V224 = Era(
    folder="v224_blank_project",
    encoding="cp932",
    mode_byte=0x00,
    title="イージーウルフ試験場",
    map_file="Cellar.mps",
    database_version=0xC1,
    common_event_version=0x8F,
    common_event_footer=0x8F,
    map_version=0x64,
    tileset_version=0xD1,
    autotiles=15,
    tilesets=("地下室",),
    game_dat_footer=0xC2,
    system_strings=55,
    system_variables=135,
    spare_rows=(7, 4, 5, 4, 1, 1, 1, 1, 1, 10),
    settings_len=22,
    saved_editor_version=224,
)


def u8(value: int) -> bytes:
    return struct.pack("<B", value)


def u16(value: int) -> bytes:
    return struct.pack("<H", value)


def u32(value: int) -> bytes:
    return struct.pack("<I", value & 0xFFFF_FFFF)


def wolf_str(era: Era, text: str) -> bytes:
    """A string: byte length including the NUL, the bytes, the NUL."""
    raw = text.encode(era.encoding) + b"\0"
    return u32(len(raw)) + raw


def counted(items: list[bytes]) -> bytes:
    return u32(len(items)) + b"".join(items)


def strings(era: Era, texts: list[str]) -> bytes:
    return counted([wolf_str(era, text) for text in texts])


def lz4_envelope(data: bytes) -> bytes:
    """An LZ4 block holding `data` as literals, behind its two sizes."""
    length = len(data)
    block = bytearray([min(length, 15) << 4])
    if length >= 15:
        rest = length - 15
        block += b"\xff" * (rest // 255) + bytes([rest % 255])
    block += data
    return u32(length) + u32(len(block)) + bytes(block)


def magic(era: Era, tail: bytes) -> bytes:
    """Unprotected database-family header: indicator, `W..OL`, mode byte, tail."""
    return b"\0W\0\0OL" + u8(era.mode_byte) + tail


# --- Game.dat -----------------------------------------------------------------


def settings(era: Era) -> bytes:
    """The engine settings at the head of Game.dat, by byte index."""
    values = {
        0: TILE_SIZE,
        1: 8,  # sprite directions
        2: 8,  # movement directions
        3: 1,
        4: 60,  # frames per second
        5: 1 if era is V3 else 0,  # shadows
        6: 1,
        7: 3,  # animation patterns
        9: 1 if era is V3 else 0,  # default hitbox
        11: 6,  # line spacing
        12: 9,  # spacing between choices
        15: 4,
        16: 4,
        17: 5,  # font language
        20: 1,
        21: 1,
    }
    if era is V3:
        values |= dict.fromkeys((22, *range(24, 34), 35, 37, 38, 40), 1)
        values[36] = 3
    return bytes(values.get(index, 0) for index in range(era.settings_len))


def game_dat(era: Era) -> bytes:
    texts = [""] * (14 if era is V3 else 9)
    texts[0] = era.title
    texts[3] = "MS Gothic"
    # Character speed per speed step, then the version word and the screen size.
    words = [0, 1, 1, 2, 2, 4, 4, 8, 8, 16, 16, 32, 32, 64, 64]
    words += [LATEST_VERSION_WORD, *SCREEN, era.saved_editor_version]
    head = b"\0W\0\0OL\0FM" + u8(era.mode_byte)
    head += counted_bytes(settings(era)) + strings(era, texts)
    tail = u32(0) + u32(len(words)) + b"".join(map(u16, words)) + u32(0) + u32(0)
    tail += u8(era.game_dat_footer)
    # The size word counts every byte of the file but the footer.
    size = len(head) + 4 + len(tail) - 1
    return head + u32(size) + tail


def counted_bytes(data: bytes) -> bytes:
    return u32(len(data)) + data


# --- Databases ----------------------------------------------------------------


@dataclass(frozen=True)
class Field:
    name: str
    is_string: bool = False
    default: int = 0
    kind: int = 0
    choices: tuple[str, ...] = ()


@dataclass(frozen=True)
class Table:
    """One database type: the schema and the value of each of its rows."""

    name: str
    fields: tuple[Field, ...]
    rows: list[dict[int, int | str]]
    # A user database starts with a field in the schema and none in the data.
    stored_fields: bool = True


def project(era: Era, tables: list[Table]) -> bytes:
    out = u32(len(tables))
    for table in tables:
        out += wolf_str(era, table.name)
        out += strings(era, [field.name for field in table.fields])
        out += strings(era, [""] * len(table.rows))
        out += wolf_str(era, "")  # description
        kinds = [field.kind for field in table.fields]
        out += counted_bytes(bytes(kinds + [0] * (100 - len(kinds))))
        out += strings(era, [""] * len(table.fields))
        out += counted([strings(era, list(field.choices)) for field in table.fields])
        out += counted([u32(0) for _ in table.fields])  # no number arguments
        out += counted([u32(field.default) for field in table.fields])
    return out


def database(era: Era, tables: list[Table]) -> bytes:
    payload = u32(len(tables))
    for table in tables:
        fields = table.fields if table.stored_fields else ()
        ints = [i for i, field in enumerate(fields) if not field.is_string]
        texts = [i for i, field in enumerate(fields) if field.is_string]
        payload += b"\xfe\xff\xff\xff" + u32(0) + u32(len(fields))
        for index, field in enumerate(fields):
            slot = texts.index(index) + 2000 if field.is_string else ints.index(index) + 1000
            payload += u32(slot)
        payload += u32(len(table.rows))
        for row in table.rows:
            payload += b"".join(u32(int(row.get(i, fields[i].default))) for i in ints)
            payload += b"".join(wolf_str(era, str(row.get(i, ""))) for i in texts)
    payload += u8(era.database_version)
    if era.database_version == 0xC4:
        payload = lz4_envelope(payload)
    return magic(era, b"FM\0") + u8(era.database_version) + payload


def plain_table(name: str, rows: int, *fields: Field) -> Table:
    return Table(name, fields, [{} for _ in range(rows)])


def sound_table(name: str, rows: int) -> Table:
    fields = (
        Field("File", is_string=True, kind=1),
        Field("Volume", default=100),
        Field("Pitch", default=100),
        Field("Extra"),
    )
    return plain_table(name, rows, *fields)


def system_tables(era: Era) -> list[Table]:
    """The 28 system database types, in the order the engine indexes them."""
    map_fields = (
        Field("Map file", is_string=True, kind=1, choices=("MapData",)),
        Field("Music number", default=-1, kind=2),
        Field("Ambient number", default=-1, kind=2),
        Field("Backdrop number", kind=3),
        Field("Fog number", default=-2, kind=2),
        Field("Music file", is_string=True, kind=1),
        Field("Ambient file", is_string=True, kind=1),
        Field("Backdrop file", is_string=True, kind=1),
    )
    text_colours = [(255, 255, 255)] + [(0, 0, 0)] * 9
    text_colours += [(255, 255, 255), (176, 176, 208)] + [(0, 0, 0)] * 3
    colours = Table(
        "Text colours",
        (Field("Red"), Field("Green"), Field("Blue")),
        [dict(enumerate(colour)) for colour in text_colours],
    )
    windows = Table(
        "Window art",
        (Field("File", is_string=True, kind=1), Field("Mode")),
        [{1: 1}, {}, {1: 1}],
    )
    backdrops = Table(
        "Backdrops and fog",
        (Field("File", is_string=True, kind=1), Field("Speed X"), Field("Loop"), Field("Speed Y")),
        [{2: 1}, {2: 1}, {}],
    )
    number = Field("Number")
    file = Field("File", is_string=True, kind=1)
    spare = [
        plain_table("Variables" if i == 0 else f"Spare variables {i}", rows)
        for i, rows in enumerate(era.spare_rows)
    ]
    return [
        Table("Maps", map_fields, [{0: f"MapData/{era.map_file}"}]),
        sound_table("Music tracks", 16),
        sound_table("Ambient tracks", 6),
        sound_table("Sound effects", 20),
        plain_table("String variables", 10),
        plain_table("System text", era.system_strings),
        plain_table("System values", era.system_variables),
        plain_table("Places", 10, Field("Map"), Field("X"), Field("Y")),
        plain_table("Actor sprites", 10, file),
        plain_table("Shadow sprites", 4, file),
        windows,
        plain_table("Transitions", 1, file),
        colours,
        backdrops,
        *spare,
        plain_table("Portraits", 12, file),
        *(plain_table("", 1, number) for _ in range(3)),
    ]


def user_tables() -> list[Table]:
    """Ten empty types, the shape of a user or changeable database."""
    return [Table("", (Field(""),), [{}], stored_fields=False) for _ in range(10)]


# --- Common events, tilesets, maps --------------------------------------------


def common_event(era: Era, event_id: int) -> bytes:
    """A call-only event holding one blank line."""
    footered = era.common_event_version >= 0x92
    blank_line = u8(1) + u32(0) + u8(0) + u8(0) + u8(0)
    if footered:
        blank_line += u8(0)
    out = u8(0x8E) + u32(event_id) + u8(0x20) + u32(2_000_000) + u32(0) + u8(0) + u8(0)
    out += wolf_str(era, "")
    out += u32(1) + blank_line
    out += wolf_str(era, "") + wolf_str(era, "") + u8(0x8F)  # description, memo
    out += strings(era, [""] * 11)  # argument names
    out += counted_bytes(bytes(10))  # argument entry modes
    out += counted([strings(era, []) for _ in range(10)])  # argument choice labels
    out += counted([u32(0) for _ in range(10)])  # argument choice values
    out += u32(5) + bytes(5 * 4) + u8(0x90)  # number argument defaults
    out += u32(0)  # colour
    out += b"".join(wolf_str(era, "") for _ in range(100))  # self variable names
    out += u8(0x91) + wolf_str(era, "")  # return variable name
    if footered:
        out += u8(0x92) + wolf_str(era, "") + u32(0xFFFF_FFFF) + u8(0x92)
    else:
        out += u8(0x91)
    return out


def common_events(era: Era) -> bytes:
    payload = counted([common_event(era, event_id) for event_id in range(10)])
    payload += u8(era.common_event_footer)
    if era.common_event_version == 0x93:
        payload = lz4_envelope(payload)
    return magic(era, b"FC\0") + u8(era.common_event_version) + payload


def tile_flags(index: int) -> int:
    """Open ground, then a row of walls (tiles 8..16) and one of counters."""
    if 8 <= index < 16:
        return 0x0F
    if 16 <= index < 24:
        return 0x8F
    return 0


def tilesets(era: Era) -> bytes:
    tiles = 40 if era is V3 else 200
    out = magic(era, b"FM\0") + u8(era.tileset_version) + u32(len(era.tilesets))
    for name in era.tilesets:
        out += wolf_str(era, name) + wolf_str(era, "")
        out += b"".join(wolf_str(era, "") for _ in range(era.autotiles))
        out += u8(0xFF) + counted_bytes(bytes(tiles))
        out += u8(0xFF) + counted([u32(tile_flags(i)) for i in range(tiles)])
    return out + u8(0xCF)


def blank_map(era: Era) -> bytes:
    """A 20x15 map with no events."""
    payload = wolf_str(era, "") + u32(0) + u32(WIDTH) + u32(HEIGHT) + u32(0)
    if era.map_version >= 0x67:
        # Layer count, then -1: the tile grid is left out.
        payload += u32(0) + u32(LAYERS) + u32(-1)
    else:
        # Every cell is the first autotile.
        payload += u32(100_000) * (WIDTH * HEIGHT * LAYERS)
    payload += u8(0x66)
    head = bytes(10) + b"WOLFM\0" + u8(era.mode_byte) + bytes(3)
    head += u32(era.map_version) + u8(era.map_version + 1)
    return head + (lz4_envelope(payload) if era.map_version >= 0x65 else payload)


def map_tree() -> bytes:
    """One root map."""
    return bytes(10) + u8(0x90) + u32(1) + u32(-1) + u32(0) + u8(0xBC)


def project_files(era: Era) -> dict[str, bytes]:
    """Every file of one project, keyed by its path under the project folder."""
    system = system_tables(era)
    basic = {
        "Game.dat": game_dat(era),
        "MapTree.dat": map_tree(),
        "TileSetData.dat": tilesets(era),
        "CommonEvent.dat": common_events(era),
        "SysDatabase.project": project(era, system),
        "SysDatabase.dat": database(era, system),
    }
    for name in ("DataBase", "CDataBase"):
        basic[f"{name}.project"] = project(era, user_tables())
        basic[f"{name}.dat"] = database(era, user_tables())
    files = {f"Data/BasicData/{name}": data for name, data in basic.items()}
    files[f"Data/MapData/{era.map_file}"] = blank_map(era)
    return files


def expected_files() -> dict[Path, bytes]:
    return {
        FIXTURES / era.folder / name: data
        for era in (V3, V224)
        for name, data in project_files(era).items()
    }


def stale_files(expected: dict[Path, bytes]) -> list[Path]:
    """Files in the project folders that this script does not write."""
    return [
        path
        for era in (V3, V224)
        for path in sorted((FIXTURES / era.folder).rglob("*"))
        if path.is_file() and path not in expected
    ]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="compare, write nothing")
    args = parser.parse_args()
    expected = expected_files()
    stale = stale_files(expected)
    if args.check:
        changed = [p for p, data in expected.items() if not p.is_file() or p.read_bytes() != data]
        for path in changed + stale:
            print(f"out of date: {path.relative_to(FIXTURES)}", file=sys.stderr)
        return 1 if changed or stale else 0
    for path in stale:
        path.unlink()
    for path, data in expected.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    print(f"wrote {len(expected)} files under {FIXTURES}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
