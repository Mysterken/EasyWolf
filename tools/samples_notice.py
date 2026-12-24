#!/usr/bin/env python3
"""
tools/samples_notice.py

Says, after a test run, that tests were skipped for want of the official sample games. A test
that finds no sample returns early and counts as passed, and nextest shows nothing a passing
test prints, so without this the run looks complete. `just test` and `just test-fast` end with
it; it prints nothing when every sample is installed and never fails the run.
"""

from __future__ import annotations

import os
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ROLES = ("sample_ja", "sample_en", "sample_v224")


def notice(fixtures: Path) -> str | None:
    """What to say about the fixtures folder `fixtures`, or `None` when no sample is missing."""
    missing = [role for role in ROLES if not (fixtures / role).is_dir()]
    if not missing:
        return None
    return (
        f"SKIPPED TESTS: sample games not installed ({', '.join(missing)}).\n"
        "The tests that need them did not run, although they are counted as passed above.\n"
        "Install them with 'just setup-samples', then run 'just test-samples'."
    )


def main() -> None:
    fixtures = os.environ.get("EASYWOLF_FIXTURES")
    text = notice(Path(fixtures) if fixtures is not None else ROOT / ".targets" / "fixtures")
    if text:
        print(f"\n{text}")


if __name__ == "__main__":
    main()
