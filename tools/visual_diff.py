#!/usr/bin/env python3
"""
tools/visual_diff.py: the generic half of a native-versus-engine frame comparison.

Three small pieces, none of which knows a game:

* `region_diff`: a font- and noise-tolerant diff of two frames. Frames are cut into 4 x 4 blocks. A block
  counts as different when a pixel differs by more than CHANNEL_TOLERANCE and the block's total luminance
  differs by more than LUMA_TOLERANCE of full scale, so a glyph drawn one pixel further along (the same ink)
  is forgiven and a block that is filled in one frame only is not. `ignore` blocks (what repeat runs
  disagree on) are left out of the count.
* `local_density`: how much of a frame that passes overall still differs in one spot. A changed word or digit
  is far below golden_compare's whole-frame pass line, so it is measured on its own: the pixels of the diff
  picture that no neighbour within LOCAL_RADIUS explains, counted in the densest LOCAL_WINDOW square.
* `classify`: what the verdicts of two runs against the native game make of one checkpoint: a stable
  difference (`visual_diff`), `same`, `noise` when the runs disagree or either side is flaky, or
  `size_mismatch` when the frames' aspect ratios differ, so they cannot be compared at all.
* `failure`: why a whole game yielded no comparison (it did not boot natively, or the harness failed).
* `make_card` / `write_card` / `summary`: the per-game result card and the summary that
  `tools/candidates.py visual` turns into ledger cards.

Frames of different sizes with the same aspect ratio are resampled by `golden_compare` to the smaller
size before they are scored (the factors are logged per checkpoint). Unscaled frames pass at
golden_compare's 2 % diff; resampled ones at SCALED_PASS_PERCENT, because a game that matches can score
up to about 3.5 % once its window has been stretched by another filter than ours.

A frame is the tuple of `tools/crop_golden.decode_png`: (width, height, bytes per pixel, pixel bytes).
"""

from __future__ import annotations

import json
import os
import re

BLOCK = 4
CHANNEL_TOLERANCE = 8
LUMA_TOLERANCE = 0.04
# The diff a checkpoint scored on resampled frames still passes at (unscaled ones keep golden_compare's 2 %):
# the game's own stretch and our filter differ on every hard edge of detailed art.
SCALED_PASS_PERCENT = 4.0
# A passing checkpoint with this many unexplained pixels in one LOCAL_WINDOW square is a `local_diff`, not
# `same`. Anti-aliasing speckle on equal text stays below it, one changed glyph does not.
LOCAL_PIXELS = 40
LOCAL_WINDOW = 16
LOCAL_RADIUS = 1        # ink drawn this far off is explained: resampled art edges and rounding
LOCAL_TOLERANCE = 40    # per colour channel
# A checkpoint whose native-versus-native or engine-versus-engine diff is above this share of blocks is flaky.
NOISE_PERCENT = 2.0


def _luma_sum(px, bpp, width, bx, by, bw, bh):
    total = 0
    for y in range(by, by + bh):
        row = (y * width + bx) * bpp
        for x in range(bw):
            o = row + x * bpp
            total += (299 * px[o] + 587 * px[o + 1] + 114 * px[o + 2]) // 1000
    return total


def region_diff(a, b, ignore=None) -> dict:
    """The tolerant diff of frames `a` and `b`: {size_mismatch, blocks, judged, mismatched, percent, flags}.

    `flags` is one byte per block (1 = different), the `ignore` argument of a later call. `percent` is the
    share of judged blocks that differ."""
    (wa, ha, ba, pa), (wb, hb, bb, pb) = a, b
    bw_count, bh_count = (wa + BLOCK - 1) // BLOCK, (ha + BLOCK - 1) // BLOCK
    total = bw_count * bh_count
    if (wa, ha) != (wb, hb):
        return {"size_mismatch": True, "blocks": total, "judged": total, "mismatched": total, "percent": 100.0,
                "flags": bytearray(b"\x01" * total)}
    flags = bytearray(total)
    limit = LUMA_TOLERANCE * 255 * BLOCK * BLOCK
    for by in range(bh_count):
        y0, y1 = by * BLOCK, min(ha, by * BLOCK + BLOCK)
        if ba == bb and pa[y0 * wa * ba:y1 * wa * ba] == pb[y0 * wa * bb:y1 * wa * bb]:
            continue
        for bx in range(bw_count):
            x0, x1 = bx * BLOCK, min(wa, bx * BLOCK + BLOCK)
            moved = False
            for y in range(y0, y1):
                for x in range(x0, x1):
                    oa, ob = (y * wa + x) * ba, (y * wa + x) * bb
                    if (abs(pa[oa] - pb[ob]) > CHANNEL_TOLERANCE or abs(pa[oa + 1] - pb[ob + 1]) > CHANNEL_TOLERANCE
                            or abs(pa[oa + 2] - pb[ob + 2]) > CHANNEL_TOLERANCE):
                        moved = True
                        break
                if moved:
                    break
            if not moved:
                continue
            la = _luma_sum(pa, ba, wa, x0, y0, x1 - x0, y1 - y0)
            lb = _luma_sum(pb, bb, wa, x0, y0, x1 - x0, y1 - y0)
            if abs(la - lb) > limit:
                flags[by * bw_count + bx] = 1
    judged = total - (sum(1 for f in ignore if f) if ignore else 0)
    mismatched = sum(1 for n, f in enumerate(flags) if f and not (ignore and ignore[n]))
    return {"size_mismatch": False, "blocks": total, "judged": judged, "mismatched": mismatched,
            "percent": round(100.0 * mismatched / judged, 3) if judged else 0.0, "flags": flags}


def _red_pixels(diff):
    width, height, bpp, px = diff
    px = bytes(px)
    red = b"\xff\x00\x00"
    for y in range(height):
        row = px[y * width * bpp:(y + 1) * width * bpp]
        at = row.find(red)
        while at >= 0:
            if at % bpp == 0:
                yield at // bpp, y
            at = row.find(red, at + 1)


def _matched(source, other, x, y) -> bool:
    """Whether `other` has the colour of `source` at (x, y) within LOCAL_RADIUS pixels of it."""
    width, height, bpp, px = source
    o_width, o_height, o_bpp, o_px = other
    i = (y * width + x) * bpp
    r, g, b = px[i], px[i + 1], px[i + 2]
    for oy in range(max(0, y - LOCAL_RADIUS), min(o_height, y + LOCAL_RADIUS + 1)):
        for ox in range(max(0, x - LOCAL_RADIUS), min(o_width, x + LOCAL_RADIUS + 1)):
            j = (oy * o_width + ox) * o_bpp
            if (abs(o_px[j] - r) <= LOCAL_TOLERANCE and abs(o_px[j + 1] - g) <= LOCAL_TOLERANCE
                    and abs(o_px[j + 2] - b) <= LOCAL_TOLERANCE):
                return True
    return False


def local_density(diff, native, engine) -> int:
    """The most unexplained pixels in one LOCAL_WINDOW square. `diff` paints a differing pixel pure red."""
    half = LOCAL_WINDOW // 2
    cells: dict = {}
    for x, y in _red_pixels(diff):
        if not (_matched(engine, native, x, y) and _matched(native, engine, x, y)):
            key = (x // half, y // half)
            cells[key] = cells.get(key, 0) + 1
    most = 0
    for cx, cy in cells:
        for x in (cx - 1, cx):
            for y in (cy - 1, cy):
                most = max(most, sum(cells.get((x + dx, y + dy), 0) for dx in (0, 1) for dy in (0, 1)))
    return most


def scaled_verdict(verdict, score) -> str:
    """golden_compare's verdict of a checkpoint it scored resampled, at the pass line of such frames."""
    if verdict == "fail" and score is not None and score <= SCALED_PASS_PERCENT:
        return "pass"
    return verdict


def classify(verdicts, native_noise=False, engine_noise=False, single_pass=False) -> str:
    """One checkpoint of a game from the golden_compare verdicts of its runs (one per native run).
    With `single_pass`, one passing run settles it: a second run is only needed to confirm a difference. A lone
    `local_diff` run keeps its name, so scoring such a run again never loses the difference."""
    if verdicts and all(v == "size_mismatch" for v in verdicts):
        return "size_mismatch"
    if single_pass and list(verdicts) in (["pass"], ["local_diff"]) and not (native_noise or engine_noise):
        return "same" if verdicts[0] == "pass" else "local_diff"
    if len(verdicts) < 2 or any(v not in ("pass", "fail", "inconclusive", "local_diff") for v in verdicts):
        return "uncomparable"
    if native_noise or engine_noise:
        return "noise"
    if all(v == "pass" for v in verdicts):
        return "same"
    if all(v == "local_diff" for v in verdicts):
        return "local_diff"
    if all(v in ("fail", "local_diff") for v in verdicts):
        return "visual_diff"
    if all(v == "inconclusive" for v in verdicts):
        return "inconclusive"
    return "noise"


def failure(booted: bool, checkpoints: dict, hook_problems):
    """{kind, signature} for a game that gave nothing to compare, else None. `boot_native_fail`: the native game
    never presented a checkpoint. `harness_fail`: it booted, but a checkpoint could not be compared."""
    broken = [c for c in checkpoints.values() if c.get("class") == "uncomparable"]
    if booted and not broken:
        return None
    problems = [re.sub(r"^run \d+(?: attempt \d+: [a-z0-9]+)?: ", "", p) for p in hook_problems or []]
    errors = [re.sub(r"^(?:cannot compare: )?\w+: ", "", e) for c in broken for e in c.get("errors") or []]
    found = (problems + errors) if not booted else (errors + problems)
    return {"kind": "harness_fail" if booted else "boot_native_fail",
            "signature": found[0] if found else "no reason recorded"}


def make_card(game: dict, booted: bool, frames: int, checkpoints: dict, hook_problems=None) -> dict:
    """The result card of one game: `checkpoints` maps a name to {score, class, verdicts, ...}."""
    return {
        "game": dict(game), "booted": bool(booted), "frames": int(frames), "checkpoints": dict(checkpoints),
        "differs": sorted(n for n, c in checkpoints.items() if c.get("class") == "visual_diff"),
        "local": sorted(n for n, c in checkpoints.items() if c.get("class") == "local_diff"),
        "noisy": sorted(n for n, c in checkpoints.items() if c.get("class") == "noise"),
        "size_mismatch": sorted(n for n, c in checkpoints.items() if c.get("class") == "size_mismatch"),
        "hook_problems": list(hook_problems or []),
        "failure": failure(booted, checkpoints, hook_problems),
    }


def card_markdown(card: dict) -> str:
    game = card["game"]
    lines = [f"# {game.get('id', '?')}", "",
             f"- natively booted: {'yes' if card['booted'] else 'no'}",
             f"- frames captured: {card['frames']}"]
    for key in ("version", "exe_sha256_12", "api", "counter", "ups", "mode", "size", "distinct_checkpoint_frames", "run_seconds", "seconds"):
        if game.get(key) not in (None, ""):
            lines.append(f"- {key}: {game[key]}")
    for name, c in sorted(card["checkpoints"].items()):
        if c.get("scale"):
            lines.append(f"- {name} resampled: native {c['scale']['native']:.4f} engine {c['scale']['engine']:.4f}")
    lines += ["", "| checkpoint | diff % | class | verdicts |", "|---|---|---|---|"]
    for name, c in sorted(card["checkpoints"].items()):
        score = c.get("score")
        lines.append(f"| {name} | {score:.2f} | {c.get('class')} | {', '.join(c.get('verdicts') or [])} |"
                     if isinstance(score, (int, float)) else f"| {name} | - | {c.get('class')} | {', '.join(c.get('verdicts') or [])} |")
    lines += ["", f"differs: {', '.join(card['differs']) or 'none'}", f"local differences: {', '.join(card.get('local') or []) or 'none'}",
              f"noisy: {', '.join(card['noisy']) or 'none'}",
              f"size mismatch: {', '.join(card.get('size_mismatch') or []) or 'none'}", ""]
    lines += ["hook problems:"] + [f"- {p}" for p in card["hook_problems"]] if card["hook_problems"] else ["hook problems: none"]
    return "\n".join(lines) + "\n"


def write_card(folder: str, card: dict) -> None:
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, "card.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump(card, f, indent=2)
    with open(os.path.join(folder, "card.md"), "w", encoding="utf-8", newline="\n") as f:
        f.write(card_markdown(card))


def summary(cards, commit="unknown") -> dict:
    """What `tools/candidates.py visual` reads: one entry per game, its checkpoints' classes and scores."""
    games = []
    for card in cards:
        game = card["game"]
        games.append({"id": game.get("id"), "version": game.get("version", ""), "exe_sha256_12": game.get("exe_sha256_12", ""),
                      "link_date": game.get("link_date", ""), "seconds": game.get("seconds", 0), "booted": card["booted"],
                      "failure": card.get("failure"),
                      "checkpoints": {n: {"class": c.get("class"), "score": c.get("score"),
                                          **{k: c[k] for k in ("cause", "evidence") if c.get(k)}}
                                      for n, c in card["checkpoints"].items()}})
    return {"commit": commit, "games": games}
