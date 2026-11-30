# tools/pe_icon.py
"""
Reads the icon of a Windows executable, standard library only.

A WOLF game's icon is the icon resource of its `Game.exe`: one icon group
(RT_GROUP_ICON) naming a set of images (RT_ICON). This module walks the resource tree of
the PE file, picks the largest image of the first group and decodes it: 32-bit and 24-bit
DIBs (alpha channel, or the AND mask), 8-bit, 4-bit and 1-bit paletted DIBs with the AND
mask, and PNG-compressed entries.

    python3 tools/pe_icon.py GAME.EXE        prints which icon the executable carries
    python3 tools/pe_icon.py GAME.EXE OUT.ico   also writes it as a Windows .ico file

`extract_ico` / `save_ico` write the icon group of an executable back out as a Windows `.ico`
file (every image of the group, byte for byte), for the Windows build to link as a resource.

`load_icon` never raises for a bad file: it answers with a `Found` whose `kind` says what
there is, so a build can fall back to a generic icon.
"""

import hashlib
import struct
import sys
from dataclasses import dataclass
from pathlib import Path

from icon_image import PNG_SIGNATURE, Image, ImageError, decode_png

RT_ICON = 3
RT_GROUP_ICON = 14
RT_VERSION = 16
# `VS_VERSIONINFO`: the key, then `VS_FIXEDFILEINFO`, which starts with this signature.
VERSION_KEY = "VS_VERSION_INFO\0".encode("utf-16-le")
FIXED_INFO_AT = 40
FIXED_INFO_LEN = 52
FIXED_INFO_SIGNATURE = 0xFEEF04BD

# The image the runtime's stock icon carries (SHA-256 of its RT_ICON payload). A game that
# kept it has no icon of its own.
STOCK_DIGEST = "230b5810cac3cd9110109976a660f0ec0e4794c9a106acaf1eec518cd35620cb"

# What an executable can carry.
CUSTOM = "custom"
STOCK = "stock"
NONE = "none"
UNREADABLE = "unreadable"


class PeError(ValueError):
    """The bytes are not a PE file this module can walk."""


class NoResources(PeError):
    """A PE file without a resource section."""


@dataclass
class Found:
    kind: str
    image: Image = None
    detail: str = ""


def _u16(data, at):
    if at < 0 or at + 2 > len(data):
        raise PeError("read past the end of the file")
    return struct.unpack_from("<H", data, at)[0]


def _u32(data, at):
    if at < 0 or at + 4 > len(data):
        raise PeError("read past the end of the file")
    return struct.unpack_from("<I", data, at)[0]


class _Resources:
    """The resource section of one PE file."""

    def __init__(self, data):
        self.data = data
        if data[:2] != b"MZ":
            raise PeError("not a PE file")
        pe = _u32(data, 0x3C)
        if data[pe:pe + 4] != b"PE\0\0":
            raise PeError("no PE signature")
        coff = pe + 4
        sections = _u16(data, coff + 2)
        optional_size = _u16(data, coff + 16)
        optional = coff + 20
        magic = _u16(data, optional)
        if magic == 0x10B:
            directories = optional + 96
        elif magic == 0x20B:
            directories = optional + 112
        else:
            raise PeError("unknown optional header")
        self.sections = []
        table = optional + optional_size
        for i in range(min(sections, 96)):
            at = table + 40 * i
            virtual_size, virtual_address, raw_size, raw_pointer = struct.unpack_from(
                "<IIII", data, at + 8
            )
            self.sections.append((virtual_address, max(virtual_size, raw_size), raw_pointer))
        rva, size = struct.unpack_from("<II", data, directories + 8 * 2)
        if rva == 0 or size == 0:
            raise NoResources("no resources")
        self.base = self.offset(rva)

    def offset(self, rva):
        """The file offset of `rva`."""
        for address, size, pointer in self.sections:
            if address <= rva < address + size:
                return pointer + rva - address
        raise PeError("address outside every section")

    def entries(self, directory):
        """(id or name offset, is_directory, target offset) of the entries of the resource
        directory at `directory` (relative to the resource section)."""
        at = self.base + directory
        named, ids = _u16(self.data, at + 12), _u16(self.data, at + 14)
        if named + ids > 4096:
            raise PeError("resource directory too large")
        found = []
        for i in range(named + ids):
            name, target = struct.unpack_from("<II", self.data, at + 16 + 8 * i)
            is_named = i < named
            found.append((("name", name) if is_named else ("id", name), bool(target >> 31), target & 0x7FFFFFFF))
        return found

    def leaves(self, directory, depth=0):
        """The data of every resource below `directory`, in directory order."""
        if depth > 3:
            raise PeError("resource tree too deep")
        for _, is_directory, target in self.entries(directory):
            if is_directory:
                yield from self.leaves(target, depth + 1)
            else:
                rva, size = struct.unpack_from("<II", self.data, self.base + target)
                start = self.offset(rva)
                chunk = self.data[start:start + size]
                if len(chunk) != size:
                    raise PeError("resource data is truncated")
                yield chunk

    def of_type(self, kind):
        """[(id, [data per language])] of the resources of type `kind`, in directory order."""
        for key, is_directory, target in self.entries(0):
            if key == ("id", kind) and is_directory:
                return [
                    (name, list(self.leaves(named_target, 2)))
                    for name, named_is_dir, named_target in self.entries(target)
                    if named_is_dir
                ]
        return []


def read_exe_version(exe):
    """(major, minor) of the file version the executable `exe` (bytes) carries in its version
    resource; None when it has none that can be read."""
    try:
        resources = _Resources(exe).of_type(RT_VERSION)
        info = resources[0][1][0] if resources and resources[0][1] else b""
        if (
            _u16(info, 2) < FIXED_INFO_LEN
            or info[6:6 + len(VERSION_KEY)] != VERSION_KEY
            or _u32(info, FIXED_INFO_AT) != FIXED_INFO_SIGNATURE
        ):
            return None
        # `dwFileVersionMS`, after the signature and the structure version.
        version = _u32(info, FIXED_INFO_AT + 8)
    except (PeError, struct.error, IndexError):
        return None
    return version >> 16, version & 0xFFFF


def group_images(exe):
    """[(width, height, bit count, image bytes)] for the images of the first icon group of
    the executable `exe`, largest first. Raises `PeError`."""
    try:
        resources = _Resources(exe)
    except NoResources:
        return []
    images = {
        name[1]: blobs[0] for name, blobs in resources.of_type(RT_ICON) if name[0] == "id" and blobs
    }
    groups = [blobs[0] for _, blobs in resources.of_type(RT_GROUP_ICON) if blobs]
    if not groups:
        return []
    group = groups[0]
    if _u16(group, 2) != 1:
        raise PeError("the icon group is not an icon")
    found = []
    for i in range(min(_u16(group, 4), 64)):
        at = 6 + 14 * i
        width, height = group[at], group[at + 1]
        bits = _u16(group, at + 6)
        icon_id = _u16(group, at + 12)
        blob = images.get(icon_id)
        if blob is not None:
            found.append((width or 256, height or 256, bits, blob))
    found.sort(key=lambda entry: (entry[0] * entry[1], entry[2]), reverse=True)
    return found


# --- images ---------------------------------------------------------------------------------


def decode_dib(blob):
    """An `Image` from the DIB of an icon entry: the colour bitmap, then the 1-bit AND mask
    (1 means transparent). The header height counts both."""
    if len(blob) < 40:
        raise ImageError("DIB header is truncated")
    size, width, height, _, bits, compression, _, _, _, used, _ = struct.unpack_from(
        "<IiiHHIIiiII", blob, 0
    )
    if size < 40:
        raise ImageError(f"DIB header of {size} bytes")
    top_down = height < 0
    height = abs(height) // 2
    if not 0 < width <= 1024 or not 0 < height <= 1024:
        raise ImageError(f"DIB of {width}x{height} pixels")
    if compression not in (0, 3):
        raise ImageError(f"DIB compression {compression}")
    if bits not in (1, 4, 8, 24, 32):
        raise ImageError(f"DIB of {bits} bits per pixel")

    at = size
    palette = []
    if bits <= 8:
        count = used if 0 < used <= 1 << bits else 1 << bits
        palette = [tuple(blob[at + 4 * i:at + 4 * i + 3]) for i in range(count)]
        if len(blob) < at + 4 * count:
            raise ImageError("DIB palette is truncated")
        at += 4 * count
    elif compression == 3 and size == 40:
        at += 12  # the three channel masks; only the usual BGRA layout is read

    stride = (width * bits + 31) // 32 * 4
    mask_stride = (width + 31) // 32 * 4
    if len(blob) < at + stride * height:
        raise ImageError("DIB pixels are truncated")
    mask_at = at + stride * height
    has_mask = len(blob) >= mask_at + mask_stride * height

    def row_of(y):  # file row index of image row `y` counted from the top
        return y if top_down else height - 1 - y

    pixels = bytearray(width * height * 4)
    alpha_seen = False
    for y in range(height):
        row = at + stride * row_of(y)
        for x in range(width):
            if bits == 32:
                b, g, r, a = blob[row + 4 * x:row + 4 * x + 4]
                alpha_seen |= a != 0
            elif bits == 24:
                b, g, r = blob[row + 3 * x:row + 3 * x + 3]
                a = 255
            else:
                per_byte = 8 // bits
                value = blob[row + x // per_byte]
                shift = 8 - bits * (x % per_byte + 1)
                index = (value >> shift) & ((1 << bits) - 1)
                if index >= len(palette):
                    raise ImageError("DIB palette index out of range")
                b, g, r = palette[index]
                a = 255
            to = (y * width + x) * 4
            pixels[to:to + 4] = bytes((r, g, b, a))

    # A 32-bit bitmap whose alpha channel is all zero is an old-style icon: the mask decides.
    use_mask = has_mask and (bits != 32 or not alpha_seen)
    if bits == 32 and not alpha_seen:
        for to in range(3, len(pixels), 4):
            pixels[to] = 255
    if use_mask:
        for y in range(height):
            row = mask_at + mask_stride * row_of(y)
            for x in range(width):
                if (blob[row + x // 8] >> (7 - x % 8)) & 1:
                    pixels[(y * width + x) * 4 + 3] = 0
    return Image(width, height, pixels)


def decode_entry(blob):
    """An `Image` from the data of an icon image: a PNG or a DIB."""
    if blob.startswith(PNG_SIGNATURE):
        return decode_png(blob)
    return decode_dib(blob)


# --- .ico files -------------------------------------------------------------------------------


class NoIcon(PeError):
    """An executable without an icon group to write out."""


def build_ico(entries):
    """A Windows .ico file from `entries`, [(width, height, bit count, image bytes)]: the
    header (0, 1, count), one 16-byte directory entry per image (width and height, with 0
    standing for 256, colour count 0, reserved 0, planes 1, bits per pixel, size, offset),
    then the image blocks. The blocks are the RT_ICON payloads as they are (DIB or PNG)."""
    if not 0 < len(entries) <= 0xFFFF:
        raise ValueError("an .ico file holds between 1 and 65535 images")
    out = bytearray(struct.pack("<HHH", 0, 1, len(entries)))
    offset = 6 + 16 * len(entries)
    for width, height, bits, blob in entries:
        if not (0 < width <= 256 and 0 < height <= 256):
            raise ValueError(f"an .ico image of {width}x{height} pixels")
        out += struct.pack(
            "<BBBBHHII", width % 256, height % 256, 0, 0, 1, bits, len(blob), offset
        )
        offset += len(blob)
    for _, _, _, blob in entries:
        out += blob
    return bytes(out)


def extract_ico(exe):
    """The first icon group of the executable `exe` (bytes) as the bytes of a .ico file.
    Raises `PeError` for a file that cannot be walked and `NoIcon` when it has no icon."""
    try:
        entries = group_images(exe)
    except (struct.error, IndexError) as error:
        raise PeError(f"resources not readable ({error})") from error
    if not entries:
        raise NoIcon("no icon in the executable")
    return build_ico(entries)


def save_ico(exe_path, ico_path):
    """Writes the .ico file to put into a Windows build at `ico_path` and answers what
    `exe_path` (a Game.exe, or None) carries, as `load_icon` does.

    The game's own icon is written when the executable has one. A missing executable, one
    with no icon, with the runtime's stock icon, or whose icon cannot be read gets the
    generic EASYWolf icon instead: the answer's `kind` says which of the two it was
    (`CUSTOM`, or anything else for the generic one)."""
    found = load_icon(exe_path)
    data = None
    if found.kind == CUSTOM:
        try:
            data = extract_ico(Path(exe_path).read_bytes())
        except (PeError, OSError, ValueError) as error:
            found = Found(UNREADABLE, detail=f"icon not extractable ({error})")
    if data is None:
        from make_android_icon import generic_ico

        data = generic_ico()
    Path(ico_path).write_bytes(data)
    return found


# --- the question the build asks ----------------------------------------------------------------


def read_icon(exe):
    """What the executable `exe` (bytes) carries as its icon."""
    try:
        entries = group_images(exe)
    except (PeError, struct.error, IndexError) as error:
        return Found(UNREADABLE, detail=f"resources not readable ({error})")
    if not entries:
        return Found(NONE, detail="no icon in the executable")
    for _, _, _, blob in entries:
        if hashlib.sha256(blob).hexdigest() == STOCK_DIGEST:
            return Found(STOCK, detail="the runtime's stock icon")
    problems = []
    for width, height, bits, blob in entries:
        try:
            image = decode_entry(blob)
        except (ImageError, struct.error, IndexError) as error:
            problems.append(f"{width}x{height}: {error}")
            continue
        kind = "PNG" if blob.startswith(PNG_SIGNATURE) else f"{bits}-bit"
        return Found(CUSTOM, image, f"the game's own, {image.width}x{image.height} {kind}")
    return Found(UNREADABLE, detail="no image decodes (" + "; ".join(problems) + ")")


def load_icon(path):
    """`read_icon` of the file at `path`; a missing or unreadable file is `NONE` / `UNREADABLE`."""
    if path is None:
        return Found(NONE, detail="no executable beside the Data folder")
    try:
        exe = Path(path).read_bytes()
    except OSError as error:
        return Found(UNREADABLE, detail=f"executable not readable ({error.strerror})")
    return read_icon(exe)


def main():
    if len(sys.argv) not in (2, 3):
        print("usage: pe_icon.py GAME.EXE [OUT.ico]", file=sys.stderr)
        sys.exit(2)
    if len(sys.argv) == 3:
        found = save_ico(sys.argv[1], sys.argv[2])
    else:
        found = load_icon(sys.argv[1])
    print(f"{found.kind}: {found.detail}")


if __name__ == "__main__":
    main()
