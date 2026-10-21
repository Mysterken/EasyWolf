#!/usr/bin/env python3
"""
tools/crop_golden.py

Automatically crops Windows Snipping Tool / window-mode screenshots (which contain
the Windows 11 title bar and 1px borders, e.g. 642x509) down to the exact native
game client area (e.g. 640x480).

Usage:
    python3 tools/crop_golden.py <input.png> [output.png]
"""

import sys
import os
import zlib
import struct

def decode_png(path):
    with open(path, "rb") as f:
        data = f.read()
    w, h = struct.unpack(">II", data[16:24])
    color_type = data[25]
    pos = 8
    idat = b""
    while pos < len(data):
        length, = struct.unpack(">I", data[pos:pos+4])
        ctype = data[pos+4:pos+8]
        if ctype == b"IDAT":
            idat += data[pos+8:pos+8+length]
        pos += 12 + length
    raw = zlib.decompress(idat)
    bpp = 4 if color_type == 6 else 3
    stride = 1 + w * bpp
    prev = bytearray(w * bpp)
    curr = bytearray(w * bpp)
    all_pixels = bytearray(w * h * bpp)
    for y in range(h):
        row_start = y * stride
        ftype = raw[row_start]
        row_data = raw[row_start+1:row_start+stride]
        for x in range(w * bpp):
            val = row_data[x]
            left = curr[x - bpp] if x >= bpp else 0
            up = prev[x]
            up_left = prev[x - bpp] if x >= bpp else 0
            if ftype == 0: res = val
            elif ftype == 1: res = (val + left) & 0xff
            elif ftype == 2: res = (val + up) & 0xff
            elif ftype == 3: res = (val + (left + up)//2) & 0xff
            elif ftype == 4:
                p = left + up - up_left
                pa = abs(p - left)
                pb = abs(p - up)
                pc = abs(p - up_left)
                pr = left if (pa <= pb and pa <= pc) else (up if pb <= pc else up_left)
                res = (val + pr) & 0xff
            curr[x] = res
        all_pixels[y * w * bpp : (y + 1) * w * bpp] = curr
        prev[:] = curr
    return w, h, bpp, all_pixels

def encode_png(w, h, bpp, pixels):
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xffffffff)
    header = b"\x89PNG\r\n\x1a\n"
    ihdr = chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6 if bpp == 4 else 2, 0, 0, 0))
    raw = bytearray()
    for y in range(h):
        raw.append(0) # filter 0 (none)
        raw.extend(pixels[y * w * bpp : (y + 1) * w * bpp])
    idat = chunk(b"IDAT", zlib.compress(raw, 9))
    iend = chunk(b"IEND", b"")
    return header + ihdr + idat + iend

def crop_window_screenshot(input_path, output_path=None):
    if not output_path:
        output_path = input_path

    w, h, bpp, pixels = decode_png(input_path)

    # Standard clean 640x480 or 320x240
    if (w == 640 and h == 480) or (w == 320 and h == 240):
        print(f"{input_path} is already exact native size ({w}x{h}); no cropping needed.")
        return

    # Windows 11 window mode capture: 642x509 -> client area is (1, 28, 640, 480)
    target_w, target_h = 640, 480
    if w == 642 and h == 509:
        start_x, start_y = 1, 28
    else:
        # Dynamic search for top title bar boundary
        start_y = 0
        for y in range(min(h, 60)):
            # Check row darkness / border
            row_dark = sum(1 for x in range(w) if pixels[(y*w + x)*bpp] < 15 and pixels[(y*w + x)*bpp + 1] < 15 and pixels[(y*w + x)*bpp + 2] < 15)
            if row_dark / w > 0.90:
                start_y = y
                break
        start_x = (w - target_w) // 2

    print(f"Cropping {input_path} ({w}x{h}) from ({start_x}, {start_y}) to {target_w}x{target_h}...")

    cropped = bytearray(target_w * target_h * bpp)
    for cy in range(target_h):
        sy = cy + start_y
        if sy >= h: break
        for cx in range(target_w):
            sx = cx + start_x
            if sx >= w: break
            src_idx = (sy * w + sx) * bpp
            dst_idx = (cy * target_w + cx) * bpp
            cropped[dst_idx:dst_idx+bpp] = pixels[src_idx:src_idx+bpp]

    os.makedirs(os.path.dirname(os.path.abspath(output_path)), exist_ok=True)
    with open(output_path, "wb") as f:
        f.write(encode_png(target_w, target_h, bpp, cropped))
    print(f"Successfully saved clean {target_w}x{target_h} image to {output_path}!")

if __name__ == "__main__":
    if len(sys.argv) < 2:
        print("Usage: python3 tools/crop_golden.py <input.png> [output.png]")
        sys.exit(1)
    crop_window_screenshot(sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else None)
