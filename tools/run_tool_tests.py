#!/usr/bin/env python3
"""
tools/run_tool_tests.py

Runs Python tool tests concurrently across process workers.
"""

import concurrent.futures
import subprocess
import sys
import time

TEST_FILES = [
    "tools/test_range_server.py",
    "tools/test_zip_game.py",
    "tools/test_pe_icon.py",
    "tools/test_android_icon.py",
    "tools/test_package_apk.py",
    "tools/test_build_windows.py",
    "tools/test_package_desktop.py",
    "tools/test_ksy_schemas.py",
    "tools/test_lint_boundaries.py",
    "tools/test_lint_complexity.py",
    "tools/test_lint_public_docs.py",
    "tools/test_lint_toolchain.py",
    "tools/test_freeze_fixtures.py",
    "tools/test_setup_samples.py",
    "tools/test_samples_cache.py",
    "tools/test_docker_pack.py",
    "tools/test_format_coverage_report.py",
    "tools/test_format_play_portal.py",
    "tools/test_build_docs.py",
    "tools/test_check_portal_links.py",
    "tools/test_generate_toc.py",
    "tools/test_compress_release.py",
    "tools/test_benchmark_windows.py",
    "tools/test_clippy_strict_report.py",
    "tools/test_plug.py",
    "tools/test_plug_guard.py",
    "tools/test_machine_lock.py",
    "tools/test_visual_diff.py",
]


def run_suite(path: str):
    res = subprocess.run(
        [sys.executable, "-m", "unittest", path],
        capture_output=True,
        text=True,
    )
    return path, res.returncode, res.stdout, res.stderr


def main() -> None:
    t0 = time.time()
    failed = False
    with concurrent.futures.ProcessPoolExecutor() as executor:
        for path, code, stdout, stderr in executor.map(run_suite, TEST_FILES):
            if code != 0:
                failed = True
                print(f"FAILED: {path}\n{stderr}\n{stdout}", file=sys.stderr)
            else:
                lines = [
                    line.strip()
                    for line in stderr.splitlines()
                    if "Ran " in line or line.strip() == "OK"
                ]
                summary = " - ".join(lines) if lines else "OK"
                print(f"  {path:40}: {summary}")
    dt = time.time() - t0
    if failed:
        sys.exit(1)
    print(f"All {len(TEST_FILES)} Python tool test suites passed in {dt:.2f}s.")


if __name__ == "__main__":
    main()
