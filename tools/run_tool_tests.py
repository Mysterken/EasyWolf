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
    "tools/test_serve_docs.py",
    "tools/test_docs_widgets.py",
    "tools/test_zip_game.py",
    "tools/test_pe_icon.py",
    "tools/test_android_icon.py",
    "tools/test_package_apk.py",
    "tools/test_build_windows.py",
    "tools/test_check_release.py",
    "tools/test_package_desktop.py",
    "tools/test_ksy_schemas.py",
    "tools/test_lint_boundaries.py",
    "tools/test_lint_complexity.py",
    "tools/test_lint_public_docs.py",
    "tools/test_lint_toolchain.py",
    "tools/test_freeze_fixtures.py",
    "tools/test_setup_samples.py",
    "tools/test_samples_cache.py",
    "tools/test_samples_skips.py",
    "tools/test_docker_pack.py",
    "tools/test_release_files.py",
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
    "tools/test_run_tool_tests.py",
]


# `python -m unittest PATH`, which also writes one marked line for each test it skipped.
SKIP_MARK = "SKIPPED\t"
UNITTEST = f"""
import sys, unittest
result = unittest.main(module=None, argv=["unittest", sys.argv[1]], exit=False).result
for test, reason in result.skipped:
    print({SKIP_MARK!r} + test.id() + ": " + " ".join(reason.split()), flush=True)
sys.exit(not result.wasSuccessful())
"""


def run_suite(path: str):
    res = subprocess.run(
        [sys.executable, "-c", UNITTEST, path],
        capture_output=True,
        text=True,
    )
    return path, res.returncode, res.stdout, res.stderr


def report(results) -> int:
    """Prints a line for each suite, then every skipped test with why; 1 when a suite failed."""
    failed = False
    skipped = []
    for path, code, stdout, stderr in results:
        skips = [line[len(SKIP_MARK):] for line in stdout.splitlines() if line.startswith(SKIP_MARK)]
        skipped += skips
        if code != 0:
            failed = True
            print(f"FAILED: {path}\n{stderr}\n{stdout}", file=sys.stderr)
        else:
            ran = [line.strip() for line in stderr.splitlines() if line.startswith("Ran ")]
            summary = " - ".join(ran) if ran else "OK"
            print(f"  {path:40}: {summary}" + (f" - {len(skips)} skipped" if skips else ""))
    if skipped:
        print(f"\n{len(skipped)} tests were SKIPPED, so nothing checked them:")
        for line in skipped:
            print(f"  {line}")
    return 1 if failed else 0


def main() -> None:
    t0 = time.time()
    with concurrent.futures.ProcessPoolExecutor() as executor:
        code = report(executor.map(run_suite, TEST_FILES))
    if code:
        sys.exit(code)
    dt = time.time() - t0
    print(f"All {len(TEST_FILES)} Python tool test suites passed in {dt:.2f}s.")


if __name__ == "__main__":
    main()
