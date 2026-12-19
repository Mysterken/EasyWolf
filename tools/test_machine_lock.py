#!/usr/bin/env python3
"""Tests for tools/machine_lock.py. The helper is forced on so Linux CI runs them too."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

TOOLS = Path(__file__).resolve().parent
sys.path.insert(0, str(TOOLS))

import machine_lock as ml  # noqa: E402

HOLDER = """
import sys, time
sys.path.insert(0, {tools!r})
import machine_lock as ml
lock = ml.MachineLock("t", "holder-script")
lock.acquire()
print("held", flush=True)
time.sleep(60)
"""


class MachineLockTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        patcher = mock.patch.dict(
            os.environ,
            {"EASYWOLF_LOCK_DIR": self.tmp.name, "EASYWOLF_MACHINE_LOCK": "1", "EASYWOLF_MIN_FREE_GIB": "0"},
        )
        patcher.start()
        self.addCleanup(patcher.stop)
        os.environ.pop(ml.HELD_ENV, None)
        os.environ.pop("EASYWOLF_LOCK_WAIT_S", None)

    def start_holder(self):
        proc = subprocess.Popen(
            [sys.executable, "-c", HOLDER.format(tools=str(TOOLS))],
            stdout=subprocess.PIPE,
            env=os.environ.copy(),
            text=True,
        )
        self.addCleanup(lambda: (proc.kill(), proc.wait(), proc.stdout.close()))
        self.assertEqual(proc.stdout.readline().strip(), "held")
        return proc

    def test_acquire_release_and_reacquire(self):
        lock = ml.MachineLock("t", "first")
        lock.acquire()
        info = ml.read_holder("t")
        self.assertEqual(info["pid"], os.getpid())
        self.assertEqual(info["label"], "first")
        lock.release()
        self.assertIsNone(ml.read_holder("t"))
        again = ml.MachineLock("t", wait_s=0)
        again.acquire()
        again.release()

    def test_contention_between_handles(self):
        first = ml.MachineLock("t")
        first.acquire()
        self.addCleanup(first.release)
        with self.assertRaises(ml.LockTimeout):
            ml.MachineLock("t", wait_s=0).acquire()
        other = ml.MachineLock("other", wait_s=0)
        other.acquire()
        other.release()

    def test_contention_with_another_process_and_stale_holder(self):
        proc = self.start_holder()
        self.assertTrue(ml.pid_alive(proc.pid))
        self.assertEqual(ml.read_holder("t")["pid"], proc.pid)
        with self.assertRaises(ml.LockTimeout) as ctx:
            ml.MachineLock("t", wait_s=0).acquire()
        self.assertIn(str(proc.pid), str(ctx.exception))
        # The holder dies without releasing: the kernel frees the lock, the stale info stays.
        proc.kill()
        proc.wait()
        self.assertFalse(ml.pid_alive(proc.pid))
        lock = ml.MachineLock("t", wait_s=5)
        lock.acquire()
        self.assertEqual(ml.read_holder("t")["pid"], os.getpid())
        lock.release()

    def test_waiting_message_names_holder(self):
        proc = self.start_holder()
        err = subprocess.run(
            [sys.executable, str(TOOLS / "machine_lock.py"), "run", "--name", "t", "--", sys.executable, "-c", "pass"],
            env={**os.environ, "EASYWOLF_LOCK_WAIT_S": "1"},
            capture_output=True,
            text=True,
        )
        self.assertEqual(err.returncode, ml.EXIT_REFUSED)
        self.assertIn(f"pid {proc.pid}", err.stderr)
        self.assertIn("holder-script", err.stderr)
        self.assertIn("since", err.stderr)

    def test_context_manager_is_reentrant_for_children(self):
        with ml.machine_lock("t", "outer"):
            self.assertIn("t", os.environ[ml.HELD_ENV].split(","))
            with ml.machine_lock("t", "inner"):  # would deadlock if it tried to lock again
                pass
            child = subprocess.run(
                [sys.executable, str(TOOLS / "machine_lock.py"), "run", "--name", "t", "--", sys.executable, "-c", "pass"],
                env={**os.environ, "EASYWOLF_LOCK_WAIT_S": "1"},
                capture_output=True,
                text=True,
            )
            self.assertEqual(child.returncode, 0, child.stderr)
        self.assertNotIn(ml.HELD_ENV, os.environ)

    def test_run_passes_exit_code_and_holds_lock(self):
        code = "import sys; sys.exit(7)"
        result = subprocess.run(
            [sys.executable, str(TOOLS / "machine_lock.py"), "run", "--name", "t", "--", sys.executable, "-c", code],
            env=os.environ.copy(),
        )
        self.assertEqual(result.returncode, 7)
        again = ml.MachineLock("t", wait_s=0)  # released afterwards
        again.acquire()
        again.release()

    def test_disabled_is_a_no_op(self):
        os.environ["EASYWOLF_MACHINE_LOCK"] = "0"
        first = ml.MachineLock("t")
        first.acquire()
        self.addCleanup(first.release)
        with ml.machine_lock("t"):  # does not touch the lock
            pass
        self.assertFalse(ml.enabled())

    def test_default_follows_platform(self):
        os.environ.pop("EASYWOLF_MACHINE_LOCK")
        self.assertEqual(ml.enabled(), sys.platform == "win32")

    def test_ram_guard_refuses_after_wait(self):
        with mock.patch.object(ml, "free_ram_gib", return_value=1.0):
            with self.assertRaises(ml.RamTooLow):
                ml.wait_for_ram(3.0, 0.2)
            ml.wait_for_ram(0.5, 0.2)
            ml.wait_for_ram(0, 0)  # off

    def test_ram_guard_waits_until_enough(self):
        readings = iter([1.0, 1.0, 4.0])
        with mock.patch.object(ml, "free_ram_gib", side_effect=lambda: next(readings)):
            with mock.patch.object(ml.time, "sleep"):
                ml.wait_for_ram(3.0, 30)

    def test_ram_guard_uses_env_floor(self):
        os.environ["EASYWOLF_MIN_FREE_GIB"] = "8"
        os.environ["EASYWOLF_RAM_WAIT_S"] = "0"
        with mock.patch.object(ml, "free_ram_gib", return_value=2.0):
            with self.assertRaises(ml.RamTooLow):
                with ml.machine_lock("t"):
                    self.fail("must not start")
        again = ml.MachineLock("t", wait_s=0)  # the lock was released by the refusal
        again.acquire()
        again.release()

    def test_free_ram_is_plausible(self):
        free = ml.free_ram_gib()
        if free is not None:
            self.assertGreater(free, 0)
            self.assertLess(free, 4096)


if __name__ == "__main__":
    unittest.main()
