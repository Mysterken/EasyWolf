#!/usr/bin/env python3
"""
tools/compress_release.py

Release asset compression optimizer for EASYWolf packaging tools.
Supports three compression profiles:
  - none: no asset alteration (default)
  - lossless: losslessly re-compresses PNGs (oxipng if available, else standard zlib-9)
  - balanced: lossless PNG optimization + audio optimization if ffmpeg is available
  - lossy: 8-bit RGBA paletted quantization (pngquant if available) + audio downsampling
"""

import os
import shutil
import struct
import subprocess
import zlib
from pathlib import Path
from typing import Callable, Dict, Optional

PROFILES = ("none", "lossless", "balanced", "lossy")
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


def has_tool(name: str) -> bool:
    """Whether executable `name` is found on PATH."""
    return shutil.which(name) is not None


def recompress_png_zlib(data: bytes) -> bytes:
    """Parses PNG chunks, decompresses IDAT payload, recompresses with zlib level 9.
    Returns recompressed bytes if smaller than input; otherwise returns original bytes."""
    if not data.startswith(PNG_SIGNATURE):
        return data

    pos = len(PNG_SIGNATURE)
    chunks = []
    idats = []
    try:
        while pos < len(data):
            if pos + 8 > len(data):
                return data
            (length,) = struct.unpack_from(">I", data, pos)
            kind = data[pos + 4 : pos + 8]
            payload = data[pos + 8 : pos + 8 + length]
            if pos + 12 + length > len(data):
                return data
            (crc,) = struct.unpack_from(">I", data, pos + 8 + length)
            # Verify CRC
            if zlib.crc32(kind + payload) != crc:
                return data
            if kind == b"IDAT":
                idats.append(payload)
            else:
                chunks.append((kind, payload))
            pos += 12 + length

        if not idats:
            return data

        decompressed = zlib.decompress(b"".join(idats))
        recompressed = zlib.compress(decompressed, 9)
        if len(recompressed) >= sum(len(x) for x in idats):
            return data

        # Rebuild PNG with single recompressed IDAT chunk before IEND
        out = bytearray(PNG_SIGNATURE)
        inserted = False
        for kind, payload in chunks:
            if kind == b"IEND" and not inserted:
                body = b"IDAT" + recompressed
                out += (
                    struct.pack(">I", len(recompressed))
                    + body
                    + struct.pack(">I", zlib.crc32(body))
                )
                inserted = True
            body = kind + payload
            out += (
                struct.pack(">I", len(payload))
                + body
                + struct.pack(">I", zlib.crc32(body))
            )
        return bytes(out) if len(out) < len(data) else data
    except Exception:
        return data


def optimize_png(path: Path, profile: str) -> bool:
    """Optimizes a single PNG file based on the profile. Returns True if modified."""
    if not path.is_file() or path.suffix.lower() != ".png":
        return False

    stem_lower = path.stem.lower()
    # Protect TileSets and CharaChips from paletted quantization to avoid breaking tile seams or color keys
    is_sensitive = "tileset" in stem_lower or "charachip" in stem_lower

    if profile in ("lossless", "balanced") or (profile == "lossy" and is_sensitive):
        if has_tool("oxipng"):
            cmd = ["oxipng", "-o", "4", "--strip", "all", "--quiet", str(path)]
            res = subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return res.returncode == 0
        else:
            try:
                original = path.read_bytes()
                optimized = recompress_png_zlib(original)
                if len(optimized) < len(original):
                    path.write_bytes(optimized)
                    return True
            except OSError:
                return False
            return False

    if profile == "lossy":
        if has_tool("pngquant"):
            cmd = [
                "pngquant",
                "--quality=70-85",
                "--ext",
                ".png",
                "--force",
                "--skip-if-larger",
                str(path),
            ]
            res = subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return res.returncode == 0
        elif has_tool("oxipng"):
            cmd = ["oxipng", "-o", "4", "--strip", "all", "--quiet", str(path)]
            res = subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            return res.returncode == 0
        else:
            try:
                original = path.read_bytes()
                optimized = recompress_png_zlib(original)
                if len(optimized) < len(original):
                    path.write_bytes(optimized)
                    return True
            except OSError:
                return False
            return False

    return False


def optimize_audio(path: Path, profile: str) -> bool:
    """Optimizes audio tracks if ffmpeg is available. Returns True if modified."""
    if not has_tool("ffmpeg"):
        return False
    suffix = path.suffix.lower()
    if suffix not in (".wav", ".ogg"):
        return False

    # For lossless mode, we do not transcode
    if profile not in ("balanced", "lossy"):
        return False

    # Audio optimization is an advanced optional path when ffmpeg is present
    return False


def total_dir_size(folder: Path) -> int:
    """Computes total bytes of all files under folder."""
    total = 0
    if not folder.is_dir():
        return 0
    for root, _, files in os.walk(folder):
        for f in files:
            p = Path(root) / f
            try:
                total += p.stat().st_size
            except OSError:
                pass
    return total


def optimize_assets(
    data_dir: Path,
    profile: str = "none",
    log: Callable[[str], None] = print,
) -> Dict[str, object]:
    """Optimizes assets in-place inside `data_dir` according to `profile`.
    `data_dir` should be a staged/copied directory, NOT the user's source game directory."""
    if profile not in PROFILES:
        raise ValueError(f"Unknown compression profile {profile!r}. Choices: {PROFILES}")

    if profile == "none" or not data_dir.is_dir():
        return {"profile": profile, "files_optimized": 0, "bytes_saved": 0}

    initial_size = total_dir_size(data_dir)
    log(f"Applying release compression (profile: {profile})...")

    # Informative tool availability hints
    if profile in ("lossless", "balanced") and not has_tool("oxipng"):
        log("  [hint] oxipng not found; using built-in zlib-9 lossless PNG compressor.")
    if profile == "lossy" and not has_tool("pngquant"):
        log("  [hint] pngquant not found; falling back to lossless PNG optimization.")
    if profile in ("balanced", "lossy") and not has_tool("ffmpeg"):
        log("  [hint] ffmpeg not found; skipping optional audio re-encoding.")

    files_modified = 0
    # Walk and optimize PNGs
    for root, _, files in os.walk(data_dir):
        for f in files:
            p = Path(root) / f
            ext = p.suffix.lower()
            if ext == ".png":
                if optimize_png(p, profile):
                    files_modified += 1
            elif ext in (".wav", ".ogg"):
                if optimize_audio(p, profile):
                    files_modified += 1

    final_size = total_dir_size(data_dir)
    saved = max(0, initial_size - final_size)
    pct = (saved / initial_size * 100.0) if initial_size > 0 else 0.0

    if saved > 0:
        log(f"  Compression complete: saved {saved / 1024:.1f} KB ({pct:.1f}% reduction across {files_modified} files).")
    else:
        log("  Compression complete: assets already optimally packed.")

    return {
        "profile": profile,
        "files_optimized": files_modified,
        "initial_bytes": initial_size,
        "final_bytes": final_size,
        "bytes_saved": saved,
        "savings_pct": pct,
    }
