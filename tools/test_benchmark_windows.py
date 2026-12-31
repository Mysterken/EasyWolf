#!/usr/bin/env python3
"""
tools/test_benchmark_windows.py

Unit tests for tools/benchmark_windows.py.
"""

from __future__ import annotations

import json
import pathlib
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from benchmark_windows import (  # noqa: E402
    MetricDistribution,
    _ensure_clean_game_ini,
    build_active_script_payload,
    format_markdown,
    parse_active_script_spec,
    parse_args,
    parse_pacing_csvs,
    parse_target_spec,
    run_benchmarks,
    select_active_script_for_engine,
)


class TestBenchmarkWindows(unittest.TestCase):
    def test_metric_distribution_calculations(self):
        samples = [10.0, 20.0, 30.0, 40.0, 50.0]
        dist = MetricDistribution.from_samples(samples)
        self.assertEqual(dist.mean, 30.0)
        self.assertEqual(dist.median, 30.0)
        self.assertEqual(dist.min, 10.0)
        self.assertEqual(dist.max, 50.0)
        self.assertAlmostEqual(dist.stddev, 15.81, places=2)

    def test_metric_distribution_empty(self):
        dist = MetricDistribution.from_samples([])
        self.assertEqual(dist.mean, 0.0)
        self.assertEqual(dist.samples, [])

    def test_pacing_keeps_only_the_gameplay_window(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp) / "pacing.csv"
            rows = ["t_us,interval_us,render_us,tick_us,tick_late_us,input_latency_us"]
            rows += ["500000,90000,1,1,0,", "2000000,16000,1,1,0,", "3000000,17000,1,1,0,", "9000000,90000,1,1,0,"]
            log.write_text("\n".join(rows), encoding="utf-8")
            pacing = parse_pacing_csvs([log], [(1000.0, 4000.0)])
            self.assertEqual(pacing.frames, 2)
            self.assertEqual(pacing.interval_ms.max, 17.0)

    def test_run_benchmarks_dry_run(self):
        res = run_benchmarks(
            v2_game=Path("SampleV2"),
            v3_game=Path("SampleV3"),
            iterations=10,
            dry_run=True,
        )
        self.assertIn("metadata", res)
        self.assertIn("benchmarks", res)
        self.assertEqual(len(res["benchmarks"]), 6)
        self.assertTrue(res["metadata"]["dry_run"])

    def test_format_markdown_report(self):
        res = run_benchmarks(
            v2_game=Path("SampleV2"),
            v3_game=Path("SampleV3"),
            iterations=5,
            dry_run=True,
        )
        md = format_markdown(res)
        self.assertIn("# Empirical Benchmark Summary Report", md)
        self.assertIn("Cold Startup (TTI)", md)
        self.assertIn("Idle Working Set (RAM)", md)
        self.assertIn("Active Gameplay CPU", md)
        self.assertIn("GDI / USER Handles", md)

    def test_parse_pacing_csvs(self):
        with tempfile.TemporaryDirectory() as tmp:
            csv_path = Path(tmp) / "pacing.csv"
            csv_path.write_text(
                "t_us,interval_us,ticks,tick_late_us,tick_us,render_us,acquire_us,present_us,input_latency_us\n"
                "16667,16667,1,120,400,800,14000,150,12400\n"
                "33334,16700,1,150,420,850,14000,160,\n"
                "50000,16600,1,4500,410,820,14000,140,13100\n",
                encoding="utf-8",
            )
            metrics = parse_pacing_csvs([csv_path])
            self.assertIsNotNone(metrics)
            assert metrics is not None
            self.assertEqual(metrics.frames, 3)
            self.assertEqual(metrics.late_ticks_over_4ms, 1)
            self.assertIsNotNone(metrics.input_latency_ms)
            assert metrics.input_latency_ms is not None
            self.assertEqual(metrics.input_latency_ms.min, 12.4)
            self.assertEqual(metrics.input_latency_ms.max, 13.1)
            self.assertEqual(metrics.input_latency_ms.median, 12.75)
            self.assertEqual(metrics.input_latency_ms.samples, [])

    def test_ensure_clean_game_ini(self):
        with tempfile.TemporaryDirectory() as tmp:
            game_dir = Path(tmp)
            _ensure_clean_game_ini(game_dir)
            created = (game_dir / "Game.ini").read_text(encoding="ascii")
            self.assertIn("Start=0", created)
            self.assertIn("WindowModeFlag=1", created)

            (game_dir / "Game.ini").write_text("Start=1\r\nWindowModeFlag=0\r\n", encoding="ascii")
            _ensure_clean_game_ini(game_dir)
            updated = (game_dir / "Game.ini").read_text(encoding="ascii")
            self.assertIn("Start=0", updated)
            self.assertIn("WindowModeFlag=1", updated)

    def test_parse_target_spec(self):
        self.assertEqual(parse_target_spec("Sample v2=foo/bar"), ("Sample v2", Path("foo/bar")))
        self.assertEqual(parse_target_spec("foo/bar"), ("bar", Path("foo/bar")))

    def test_build_active_script_payload_from_bundle(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundle = Path(tmp) / "trace.ewbug.zip"
            with zipfile.ZipFile(bundle, "w") as zf:
                zf.writestr("manifest.json", json.dumps({"replay_ticks": 180}))
                zf.writestr(
                    "recent_input.jsonl",
                    '{"tick": 0, "down": ["down", "dik:0xD0"], "up": []}\n'
                    '{"tick": 30, "down": [], "up": ["down", "dik:0xD0"]}\n'
                    '{"tick": 45, "down": ["dik:0x2C"], "up": []}\n'
                    '{"tick": 48, "down": [], "up": ["dik:0x2C"]}\n',
                )
            label, spec = parse_active_script_spec(f"Sample v2={bundle}|down,z,z,wait:1200")
            self.assertEqual(label, "Sample v2")
            payload = build_active_script_payload(spec)
            self.assertEqual(len(payload["prelude"]), 4)
            self.assertEqual(payload["prelude"][0]["vk"], 0x28)
            self.assertEqual(payload["prelude"][3]["wait_ms"], 1200)
            self.assertEqual(payload["span_ms"], 3000)
            self.assertEqual(len(payload["events"]), 4)
            self.assertEqual(payload["events"][0]["down"], [{"vk": 0x28, "scan": 0x50, "ext": True}])
            self.assertEqual(payload["events"][2]["ms"], 750)
            self.assertEqual(payload["events"][2]["down"], [{"vk": 0x0D, "scan": 0x1C, "ext": False}])

    def test_build_active_script_payload_native_prelude_override(self):
        with tempfile.TemporaryDirectory() as tmp:
            bundle = Path(tmp) / "trace.ewbug.zip"
            with zipfile.ZipFile(bundle, "w") as zf:
                zf.writestr("manifest.json", json.dumps({"replay_ticks": 120}))
                zf.writestr(
                    "recent_input.jsonl",
                    '{"tick": 0, "down": ["dik:0x2C"], "up": []}\n'
                    '{"tick": 6, "down": [], "up": ["dik:0x2C"]}\n',
                )
            label, spec = parse_active_script_spec(
                f"Demo={bundle}|z,wait:800,z,wait:1500|z,wait:800,z,wait:1200,z,wait:600,z,wait:1500"
            )
            self.assertEqual(label, "Demo")
            payload = build_active_script_payload(spec)
            desktop_payload = select_active_script_for_engine(payload, is_wolf_desktop=True)
            native_payload = select_active_script_for_engine(payload, is_wolf_desktop=False)
            self.assertEqual(len(desktop_payload["prelude"]), 4)
            self.assertEqual(desktop_payload["prelude"][1]["wait_ms"], 800)
            self.assertEqual(len(native_payload["prelude"]), 8)
            self.assertEqual(native_payload["prelude"][5]["wait_ms"], 600)
            self.assertEqual(native_payload["prelude"][7]["wait_ms"], 1500)

    def test_parse_args_defaults(self):
        args = parse_args([])
        self.assertIsNone(args.v2_game)
        self.assertIsNone(args.v3_game)
        self.assertIsNone(args.verify_screenshots)
        self.assertEqual(args.iterations, 5)
        self.assertEqual(args.format, "markdown")
        self.assertFalse(args.dry_run)


if __name__ == "__main__":
    unittest.main()
