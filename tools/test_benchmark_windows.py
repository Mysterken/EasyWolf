#!/usr/bin/env python3
"""
tools/test_benchmark_windows.py

Unit tests for tools/benchmark_windows.py.
"""

from __future__ import annotations

import json
import pathlib
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from benchmark_windows import (
    EngineBenchmarkResult,
    MetricDistribution,
    format_markdown,
    parse_args,
    run_benchmarks,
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
        self.assertIn("Idle RAM Baseline", md)
        self.assertIn("GDI / USER Handles", md)
        self.assertIn("0 GDI Leaks", md)

    def test_parse_args_defaults(self):
        args = parse_args([])
        self.assertIsNone(args.v2_game)
        self.assertIsNone(args.v3_game)
        self.assertEqual(args.iterations, 30)
        self.assertEqual(args.format, "markdown")
        self.assertFalse(args.dry_run)


if __name__ == "__main__":
    unittest.main()
