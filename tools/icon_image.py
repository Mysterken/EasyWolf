# tools/icon_image.py
"""
Small RGBA image helpers for the Android launcher icon tools, standard library only:
a PNG writer and reader, crisp (nearest neighbour) scaling, and the composition of a
game's icon into the adaptive-icon layers.

Used by tools/pe_icon.py (reads the icon of a game's executable), tools/make_android_icon.py
(writes the resources) and tools/package_apk.py (puts a game's icon in the APK).
"""

import struct
import zlib

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


class ImageError(ValueError):
    """The bytes are not an image this module reads."""


class Image:
    """`width` x `height` pixels, 4 bytes (R, G, B, A) each, rows from the top."""

    def __init__(self, width, height, rgba=None):
        if width <= 0 or height <= 0:
            raise ImageError(f"image of {width}x{height} pixels")
        self.width = width
        self.height = height
        self.rgba = bytearray(rgba) if rgba is not None else bytearray(width * height * 4)
        if len(self.rgba) != width * height * 4:
            raise ImageError("pixel data does not match the size")

    def pixel(self, x, y):
        at = (y * self.width + x) * 4
        return tuple(self.rgba[at:at + 4])

    def colors(self):
        """The set of distinct (R, G, B, A) values."""
        data = bytes(self.rgba)
        return {data[at:at + 4] for at in range(0, len(data), 4)}

    def is_opaque(self):
        return all(self.rgba[at] == 255 for at in range(3, len(self.rgba), 4))


# --- PNG ------------------------------------------------------------------------------------


def _chunk(kind, payload):
    body = kind + payload
    return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body))


def encode_png(image):
    """An 8-bit RGBA PNG with the `Up` filter on every row: flat art compresses to almost
    nothing, and the same image always gives the same bytes."""
    stride = image.width * 4
    rows = bytearray()
    previous = bytes(stride)
    for y in range(image.height):
        row = bytes(image.rgba[y * stride:(y + 1) * stride])
        rows.append(2)
        rows += bytes((a - b) & 255 for a, b in zip(row, previous))
        previous = row
    header = struct.pack(">IIBBBBB", image.width, image.height, 8, 6, 0, 0, 0)
    return (
        PNG_SIGNATURE
        + _chunk(b"IHDR", header)
        + _chunk(b"IDAT", zlib.compress(bytes(rows), 9))
        + _chunk(b"IEND", b"")
    )


def _paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    return b if pb <= pc else c


def _unfilter(raw, width, height, bits_per_pixel):
    """The scanlines of a non-interlaced PNG with the filters undone."""
    bpp = max(1, bits_per_pixel // 8)
    stride = (width * bits_per_pixel + 7) // 8
    if len(raw) < height * (stride + 1):
        raise ImageError("PNG pixel data is truncated")
    rows = []
    previous = bytearray(stride)
    at = 0
    for _ in range(height):
        kind = raw[at]
        line = bytearray(raw[at + 1:at + 1 + stride])
        at += stride + 1
        if kind == 0:
            pass
        elif kind == 1:
            for i in range(bpp, stride):
                line[i] = (line[i] + line[i - bpp]) & 255
        elif kind == 2:
            for i in range(stride):
                line[i] = (line[i] + previous[i]) & 255
        elif kind == 3:
            for i in range(stride):
                left = line[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + ((left + previous[i]) >> 1)) & 255
        elif kind == 4:
            for i in range(stride):
                left = line[i - bpp] if i >= bpp else 0
                corner = previous[i - bpp] if i >= bpp else 0
                line[i] = (line[i] + _paeth(left, previous[i], corner)) & 255
        else:
            raise ImageError(f"PNG filter {kind}")
        rows.append(line)
        previous = line
    return rows


def _samples(line, width, channels, depth):
    """The `width * channels` samples of one scanline, each as an integer of `depth` bits."""
    count = width * channels
    if depth == 8:
        return list(line[:count])
    if depth == 16:
        return [(line[2 * i] << 8) | line[2 * i + 1] for i in range(count)]
    per_byte = 8 // depth
    mask = (1 << depth) - 1
    return [
        (line[i // per_byte] >> (8 - depth * (i % per_byte + 1))) & mask
        for i in range(count)
    ]


def decode_png(data):
    """An `Image` from a non-interlaced PNG of any colour type and bit depth.
    Raises `ImageError` for anything else."""
    if not data.startswith(PNG_SIGNATURE):
        raise ImageError("not a PNG")
    at = len(PNG_SIGNATURE)
    header = palette = transparency = None
    idat = bytearray()
    while at + 8 <= len(data):
        length, kind = struct.unpack(">I4s", data[at:at + 8])
        payload = data[at + 8:at + 8 + length]
        if len(payload) != length:
            raise ImageError("PNG chunk is truncated")
        at += 12 + length
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", payload)
        elif kind == b"PLTE":
            palette = payload
        elif kind == b"tRNS":
            transparency = payload
        elif kind == b"IDAT":
            idat += payload
        elif kind == b"IEND":
            break
    if header is None or not idat:
        raise ImageError("PNG has no header or no pixels")
    width, height, depth, color, _, _, interlace = header
    if interlace:
        raise ImageError("interlaced PNG")
    channels = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}.get(color)
    if channels is None or depth not in (1, 2, 4, 8, 16):
        raise ImageError(f"PNG colour type {color} at {depth} bits")
    if not 0 < width <= 4096 or not 0 < height <= 4096:
        raise ImageError(f"PNG of {width}x{height} pixels")
    try:
        raw = zlib.decompress(bytes(idat))
    except zlib.error as error:
        raise ImageError(f"PNG pixel data: {error}") from error
    rows = _unfilter(raw, width, height, channels * depth)
    if color == 3 and palette is None:
        raise ImageError("palette PNG without a palette")

    top = (1 << depth) - 1
    out = bytearray()
    for line in rows:
        s = _samples(line, width, channels, depth)
        for x in range(width):
            if color == 6:
                px = [v * 255 // top for v in s[4 * x:4 * x + 4]]
            elif color == 2:
                px = [v * 255 // top for v in s[3 * x:3 * x + 3]] + [255]
                if transparency is not None and len(transparency) >= 6:
                    key = struct.unpack(">3H", transparency[:6])
                    if tuple(s[3 * x:3 * x + 3]) == key:
                        px[3] = 0
            elif color == 0:
                g = s[x] * 255 // top
                px = [g, g, g, 255]
                if transparency is not None and len(transparency) >= 2:
                    if s[x] == struct.unpack(">H", transparency[:2])[0]:
                        px[3] = 0
            elif color == 4:
                g = s[2 * x] * 255 // top
                px = [g, g, g, s[2 * x + 1] * 255 // top]
            else:
                index = s[x]
                if index * 3 + 3 > len(palette):
                    raise ImageError("PNG palette index out of range")
                alpha = transparency[index] if transparency and index < len(transparency) else 255
                px = [*palette[index * 3:index * 3 + 3], alpha]
            out += bytes(px)
    return Image(width, height, out)


# --- scaling and composition ------------------------------------------------------------------


def scale_nearest(image, width, height):
    """`image` resized to `width` x `height` by picking the nearest source pixel: no new
    colours, no smoothing."""
    out = bytearray(width * height * 4)
    for y in range(height):
        sy = y * image.height // height
        for x in range(width):
            sx = x * image.width // width
            at = (sy * image.width + sx) * 4
            to = (y * width + x) * 4
            out[to:to + 4] = image.rgba[at:at + 4]
    return Image(width, height, out)


def fit_crisp(image, box):
    """`image` scaled to fit a `box` x `box` square: by the largest whole factor when it
    fits at least once, else (an image larger than the box) down by nearest neighbour,
    keeping the proportions."""
    factor = box // max(image.width, image.height)
    if factor >= 1:
        return scale_nearest(image, image.width * factor, image.height * factor)
    longest = max(image.width, image.height)
    return scale_nearest(
        image,
        max(1, image.width * box // longest),
        max(1, image.height * box // longest),
    )


def blank(width, height, color=(0, 0, 0, 0)):
    return Image(width, height, bytes(color) * (width * height))


def paste(canvas, image, left, top):
    """`image` copied onto `canvas` at (`left`, `top`), pixels as they are."""
    for y in range(image.height):
        at = (y * image.width) * 4
        to = ((top + y) * canvas.width + left) * 4
        canvas.rgba[to:to + image.width * 4] = image.rgba[at:at + image.width * 4]


def over(canvas, image):
    """`image` (same size) composited over `canvas` with its alpha. Where `image` is
    opaque or clear the pixels are copied exactly; only partial alpha is blended."""
    for at in range(0, len(canvas.rgba), 4):
        alpha = image.rgba[at + 3]
        if alpha == 0:
            continue
        if alpha == 255:
            canvas.rgba[at:at + 4] = image.rgba[at:at + 4]
            continue
        back = canvas.rgba[at + 3]
        out_alpha = alpha + back * (255 - alpha) // 255
        for c in range(3):
            canvas.rgba[at + c] = (
                image.rgba[at + c] * alpha * 255 + canvas.rgba[at + c] * back * (255 - alpha)
            ) // (out_alpha * 255)
        canvas.rgba[at + 3] = out_alpha


def centered_layer(image, size, share=66):
    """A `size` x `size` transparent layer with `image` in the middle: scaled by the largest
    whole factor that fits `share` percent of the layer, nearest neighbour."""
    fitted = fit_crisp(image, size * share // 100)
    layer = blank(size, size)
    paste(layer, fitted, (size - fitted.width) // 2, (size - fitted.height) // 2)
    return layer


def monochrome_of(layer):
    """Black where `layer` has alpha, with that alpha: the themed-icon layer."""
    out = bytearray(len(layer.rgba))
    for at in range(0, len(out), 4):
        out[at + 3] = layer.rgba[at + 3]
    return Image(layer.width, layer.height, out)
