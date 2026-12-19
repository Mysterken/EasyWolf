#!/usr/bin/env python3
"""tools/test_visual_diff.py: the tolerant frame diff, the run classification and the result card."""

import json
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import visual_diff as vd  # noqa: E402


def frame(width, height, colour=(10, 20, 30), bpp=3):
    return [width, height, bpp, bytearray(bytes(colour) + (b"\xff" if bpp == 4 else b"")) * (width * height)]


def paint(img, x0, y0, x1, y1, colour):
    w, h, bpp, px = img
    for y in range(y0, y1):
        for x in range(x0, x1):
            o = (y * w + x) * bpp
            px[o:o + 3] = bytes(colour)


class RegionDiff(unittest.TestCase):
    def test_equal_frames_score_zero(self):
        a = frame(32, 16)
        result = vd.region_diff(a, frame(32, 16))
        self.assertEqual((result["mismatched"], result["percent"], result["size_mismatch"]), (0, 0.0, False))
        self.assertEqual(result["blocks"], 8 * 4)

    def test_a_filled_region_counts_its_blocks(self):
        a, b = frame(32, 16), frame(32, 16)
        paint(b, 0, 0, 8, 8, (200, 200, 200))  # 2 x 2 blocks of 4 x 4
        result = vd.region_diff(a, b)
        self.assertEqual(result["mismatched"], 4)
        self.assertAlmostEqual(result["percent"], 100 * 4 / 32)

    def test_a_shifted_glyph_is_forgiven_a_filled_block_is_not(self):
        a, b = frame(8, 4, (0, 0, 0)), frame(8, 4, (0, 0, 0))
        paint(a, 0, 0, 2, 4, (255, 255, 255))  # a stem in the left block, the same ink one pixel along in b
        paint(b, 1, 0, 3, 4, (255, 255, 255))
        self.assertEqual(vd.region_diff(a, b)["mismatched"], 0)
        paint(b, 4, 0, 8, 4, (255, 255, 255))  # the right block is full of ink in b only
        self.assertEqual(vd.region_diff(a, b)["mismatched"], 1)

    def test_a_small_colour_step_is_below_the_channel_tolerance(self):
        a, b = frame(8, 8), frame(8, 8, (14, 24, 34))
        self.assertEqual(vd.region_diff(a, b)["mismatched"], 0)

    def test_ignored_blocks_are_not_judged(self):
        a, b = frame(32, 16), frame(32, 16)
        paint(b, 0, 0, 8, 8, (200, 200, 200))
        volatile = vd.region_diff(a, b)["flags"]
        result = vd.region_diff(a, b, ignore=volatile)
        self.assertEqual((result["mismatched"], result["judged"]), (0, 32 - 4))

    def test_other_sizes_are_one_full_mismatch(self):
        result = vd.region_diff(frame(32, 16), frame(16, 16))
        self.assertTrue(result["size_mismatch"])
        self.assertEqual(result["percent"], 100.0)

    def test_alpha_frames_compare_to_rgb_frames(self):
        self.assertEqual(vd.region_diff(frame(8, 8), frame(8, 8, bpp=4))["mismatched"], 0)


def marked(width, height, *boxes):
    """A diff picture as golden_compare paints it: red where a pixel differs, dark elsewhere."""
    img = frame(width, height, (5, 5, 5), bpp=4)
    for box in boxes:
        paint(img, *box, (255, 0, 0))
    return img


class LocalDensity(unittest.TestCase):
    def test_ink_that_one_side_lacks_is_dense(self):
        native, engine = frame(64, 64, (0, 0, 0)), frame(64, 64, (0, 0, 0))
        paint(native, 20, 20, 30, 30, (255, 255, 255))
        self.assertEqual(vd.local_density(marked(64, 64, (20, 20, 30, 30)), native, engine), 100)

    def test_ink_one_pixel_along_is_explained(self):
        native, engine = frame(64, 64, (0, 0, 0)), frame(64, 64, (0, 0, 0))
        paint(native, 20, 20, 21, 40, (255, 255, 255))
        paint(engine, 21, 20, 22, 40, (255, 255, 255))
        self.assertEqual(vd.local_density(marked(64, 64, (20, 20, 22, 40)), native, engine), 0)

    def test_scattered_pixels_stay_thin(self):
        native, engine = frame(128, 16, (0, 0, 0)), frame(128, 16, (0, 0, 0))
        boxes = [(x, 8, x + 1, 9) for x in range(0, 128, 4)]
        for box in boxes:
            paint(native, *box, (255, 255, 255))
        self.assertLess(vd.local_density(marked(128, 16, *boxes), native, engine), vd.LOCAL_PIXELS)

    def test_a_patch_across_a_cell_border_is_counted_whole(self):
        native, engine = frame(64, 64, (0, 0, 0)), frame(64, 64, (0, 0, 0))
        paint(native, 4, 4, 14, 14, (255, 255, 255))  # crosses the 8 px grid both ways
        self.assertEqual(vd.local_density(marked(64, 64, (4, 4, 14, 14)), native, engine), 100)

    def test_no_red_is_zero(self):
        self.assertEqual(vd.local_density(marked(32, 32), frame(32, 32), frame(32, 32)), 0)


class LocalClass(unittest.TestCase):
    def test_a_local_difference_in_every_run_is_not_same(self):
        self.assertEqual(vd.classify(["local_diff", "local_diff"]), "local_diff")

    def test_runs_that_disagree_about_it_are_noise(self):
        self.assertEqual(vd.classify(["local_diff", "pass"]), "noise")

    def test_a_failing_run_beside_it_is_a_visual_diff(self):
        self.assertEqual(vd.classify(["fail", "local_diff"]), "visual_diff")

    def test_a_flaky_side_is_still_noise(self):
        self.assertEqual(vd.classify(["local_diff", "local_diff"], engine_noise=True), "noise")

    def test_one_local_run_alone_is_reported_not_lost(self):
        self.assertEqual(vd.classify(["local_diff"], single_pass=True), "local_diff")

    def test_the_card_lists_it_apart_from_what_differs(self):
        card = vd.make_card({"id": "g"}, True, 2, {"a": {"class": "local_diff"}, "b": {"class": "same"}})
        self.assertEqual((card["local"], card["differs"]), (["a"], []))
        self.assertIn("local differences: a", vd.card_markdown(card))


class Classify(unittest.TestCase):
    def test_two_failing_runs_make_a_visual_diff(self):
        self.assertEqual(vd.classify(["fail", "fail"]), "visual_diff")

    def test_two_passing_runs_are_the_same(self):
        self.assertEqual(vd.classify(["pass", "pass"]), "same")

    def test_runs_that_disagree_are_noise(self):
        self.assertEqual(vd.classify(["fail", "pass"]), "noise")

    def test_a_flaky_native_or_engine_is_noise_even_when_both_fail(self):
        self.assertEqual(vd.classify(["fail", "fail"], native_noise=True), "noise")
        self.assertEqual(vd.classify(["fail", "fail"], engine_noise=True), "noise")

    def test_a_missing_or_unjudged_verdict_is_not_a_diff(self):
        self.assertEqual(vd.classify(["fail", "uncomparable"]), "uncomparable")
        self.assertEqual(vd.classify(["inconclusive", "inconclusive"]), "inconclusive")
        self.assertEqual(vd.classify([]), "uncomparable")


class SizeAndSingleRun(unittest.TestCase):
    def test_frames_that_cannot_be_compared_by_size_are_not_a_diff(self):
        self.assertEqual(vd.classify(["size_mismatch", "size_mismatch"]), "size_mismatch")
        self.assertEqual(vd.classify(["size_mismatch"]), "size_mismatch")
        self.assertEqual(vd.classify(["size_mismatch", "fail"]), "uncomparable")

    def test_one_passing_run_is_enough_when_asked_for(self):
        self.assertEqual(vd.classify(["pass"], single_pass=True), "same")
        self.assertEqual(vd.classify(["pass"]), "uncomparable")
        self.assertEqual(vd.classify(["fail"], single_pass=True), "uncomparable")

    def test_the_card_lists_size_mismatches_and_logs_the_scale(self):
        card = vd.make_card({"id": "g"}, True, 10, {
            "01_title": {"class": "same", "score": 0.5, "verdicts": ["pass"], "scale": {"native": 1.0, "engine": 0.8438}},
            "02_after_3": {"class": "size_mismatch", "score": None, "verdicts": ["size_mismatch"]}})
        self.assertEqual((card["size_mismatch"], card["differs"]), (["02_after_3"], []))
        text = vd.card_markdown(card)
        self.assertIn("native 1.0000 engine 0.8438", text)
        self.assertIn("size mismatch: 02_after_3", text)


class ScaledPassLine(unittest.TestCase):
    def test_resampled_frames_pass_up_to_their_own_line(self):
        self.assertEqual(vd.scaled_verdict("fail", vd.SCALED_PASS_PERCENT), "pass")
        self.assertEqual(vd.scaled_verdict("fail", vd.SCALED_PASS_PERCENT + 0.01), "fail")

    def test_only_a_failure_with_a_score_is_reconsidered(self):
        self.assertEqual(vd.scaled_verdict("inconclusive", 1.0), "inconclusive")
        self.assertEqual(vd.scaled_verdict("fail", None), "fail")


class Failure(unittest.TestCase):
    def test_a_game_that_did_not_boot_is_a_boot_failure_named_by_its_problem(self):
        found = vd.failure(False, {}, ["run 1: no first_frame in 40 s"])
        self.assertEqual(found["kind"], "boot_native_fail")
        self.assertEqual(found["signature"], "no first_frame in 40 s")

    def test_checkpoints_that_could_not_be_compared_are_a_harness_failure(self):
        found = vd.failure(True, {"01_title": {"class": "uncomparable", "errors": ["01_title: cannot open x"]}},
                           ["golden_compare run 1 wrote no result: boom"])
        self.assertEqual((found["kind"], found["signature"]), ("harness_fail", "cannot open x"))

    def test_a_harness_failure_without_a_checkpoint_error_names_the_problem(self):
        found = vd.failure(True, {"01_title": {"class": "uncomparable"}}, ["run 2 attempt 1: auto: powershell failed"])
        self.assertEqual(found["signature"], "powershell failed")

    def test_a_comparable_game_has_no_failure(self):
        self.assertIsNone(vd.failure(True, {"a": {"class": "visual_diff"}, "b": {"class": "size_mismatch"}}, []))

    def test_the_summary_carries_the_failure(self):
        card = vd.make_card({"id": "g"}, False, 0, {}, ["no first frame"])
        self.assertEqual(vd.summary([card])["games"][0]["failure"]["kind"], "boot_native_fail")


class Card(unittest.TestCase):
    def card(self):
        return vd.make_card(
            {"id": "game_a", "version": "v3.693", "exe_sha256_12": "abc", "api": "d3d11", "counter": "0x1000000",
             "ups": 59.8, "mode": "counter", "seconds": 90.5},
            booted=True, frames=181 * 4,
            checkpoints={"01_title": {"score": 0.4, "class": "same", "verdicts": ["pass", "pass"]},
                         "02_after_3": {"score": 31.0, "class": "visual_diff", "verdicts": ["fail", "fail"]},
                         "03_after_8": {"score": 12.0, "class": "noise", "verdicts": ["fail", "pass"]}},
            hook_problems=["no Present seen in run 2"])

    def test_the_card_names_what_differs(self):
        card = self.card()
        self.assertEqual(card["differs"], ["02_after_3"])
        self.assertEqual(card["noisy"], ["03_after_8"])
        self.assertTrue(card["booted"])
        self.assertEqual(card["frames"], 724)

    def test_the_markdown_has_one_row_per_checkpoint_and_the_problems(self):
        text = vd.card_markdown(self.card())
        self.assertIn("natively booted: yes", text)
        self.assertIn("| 02_after_3 | 31.00 | visual_diff |", text)
        self.assertIn("no Present seen in run 2", text)

    def test_a_game_that_did_not_boot_has_no_checkpoints_to_differ(self):
        card = vd.make_card({"id": "g"}, booted=False, frames=0, checkpoints={}, hook_problems=["no first frame"])
        self.assertEqual((card["booted"], card["differs"], card["noisy"]), (False, [], []))
        self.assertIn("natively booted: no", vd.card_markdown(card))

    def test_write_card_writes_json_and_markdown(self):
        with tempfile.TemporaryDirectory() as tmp:
            vd.write_card(tmp, self.card())
            with open(os.path.join(tmp, "card.json"), encoding="utf-8") as f:
                self.assertEqual(json.load(f)["game"]["id"], "game_a")
            self.assertTrue(os.path.isfile(os.path.join(tmp, "card.md")))

    def test_summary_lists_the_games_for_the_ledger(self):
        summary = vd.summary([self.card()], commit="abc1234")
        self.assertEqual(summary["commit"], "abc1234")
        game = summary["games"][0]
        self.assertEqual(game["checkpoints"]["02_after_3"]["class"], "visual_diff")
        self.assertEqual(game["id"], "game_a")


if __name__ == "__main__":
    unittest.main()
