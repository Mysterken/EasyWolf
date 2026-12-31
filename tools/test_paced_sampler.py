#!/usr/bin/env python3
"""Tests of paced_sampler.ps1 with a stand-in reading: no game, window or GPU counter."""

from __future__ import annotations

import shutil
import subprocess
import unittest
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
SHELL = shutil.which("powershell.exe") or shutil.which("pwsh")

# The work lasts 2 s; each reading takes 150 ms and fills a 300 ms slot, then one that outlasts
# the work starts and must be neither waited into the timing nor kept.
SCRIPT = r"""
$ErrorActionPreference = "Stop"
. "{sampler}"
function Read-Fake {{ param($Base) Start-Sleep -Milliseconds 150; return $Base }}
$sampler = Start-PacedSampler -Read ${{function:Read-Fake}} -ReadArgs @(7) -IntervalMs 300
$clock = [System.Diagnostics.Stopwatch]::StartNew()
while ($clock.ElapsedMilliseconds -lt 2000) {{ Start-Sleep -Milliseconds 10 }}
$work = $clock.ElapsedMilliseconds
$readings = Stop-PacedSampler $sampler
"$work $($readings.Count) $(($readings | Sort-Object -Unique) -join ',')"

function Read-Slow {{ Start-Sleep -Milliseconds 1500; return 1 }}
$sampler = Start-PacedSampler -Read ${{function:Read-Slow}} -IntervalMs 300
Start-Sleep -Milliseconds 200
$readings = Stop-PacedSampler $sampler
"$($readings.Count)"
"""


class PacedSampler(unittest.TestCase):
    @unittest.skipUnless(SHELL, "no PowerShell here")
    def test_readings_come_at_the_rate_without_slowing_the_work(self) -> None:
        script = SCRIPT.format(sampler=TOOLS / "paced_sampler.ps1")
        run = subprocess.run(
            [SHELL, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script],
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(run.returncode, 0, run.stderr)
        first, second = run.stdout.split("\n")[:2]
        work, count, values = first.split()
        self.assertLess(int(work), 2600, "the readings must not delay the work")
        # One per 300 ms slot over 2 s; a loaded machine may miss some.
        self.assertTrue(3 <= int(count) <= 8, count)
        self.assertEqual(values, "7")
        self.assertEqual(second.strip(), "0", "a reading that outlasts the work is dropped")

    def test_the_runner_reads_the_graphics_card_through_the_script(self) -> None:
        runner = (TOOLS / "benchmark_runner.ps1").read_text(encoding="utf-8")
        start = runner.index("Start-PacedSampler -Read ${function:Get-ProcessGpuSample}")
        replay = runner.index("$activeScript.events.Count -gt 0", start)
        self.assertLess(replay, runner.index("Stop-PacedSampler $gpuSampler", replay))


if __name__ == "__main__":
    unittest.main()
